//! Multi-user HTTP host. Desktop and web share the same encrypted vault service.
mod accounts;
mod backup;
mod http;
mod rpc;
mod session;

use std::sync::Arc;
use std::{env, error::Error, fs, path::PathBuf, time::Duration};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn secret(name: &str) -> Result<Zeroizing<String>> {
    let file = env::var_os(format!("{name}_FILE"));
    let value = match (env::var(name).ok(), file) {
        (None, Some(path)) => fs::read_to_string(path)?,
        (Some(value), None) => value,
        _ => return Err(format!("set exactly one of {name} or {name}_FILE").into()),
    };
    Ok(Zeroizing::new(value))
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut key = Zeroizing::new([0u8; 32]);
    hex::decode_to_slice(secret("CLOUDNOTES_KEY")?.trim(), key.as_mut())
        .map_err(|_| "CLOUDNOTES_KEY must contain 64 hex characters")?;
    let args: Vec<_> = env::args_os().skip(1).collect();
    if !args.is_empty() {
        if args.len() != 4 || args[0] != "--restore" || args[2] != "--target" {
            return Err("usage: cloudnotes-server --restore ARCHIVE --target EMPTY_DIR".into());
        }
        backup::restore(args[1].as_ref(), args[3].as_ref(), *key)?;
        println!("CloudNotes restored successfully.");
        return Ok(());
    }
    let bind = env::var("CLOUDNOTES_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let data = PathBuf::from(
        env::var_os("CLOUDNOTES_DATA_DIR").unwrap_or_else(|| ".cloudnotes-web".into()),
    );
    let dist = PathBuf::from(
        env::var_os("CLOUDNOTES_STATIC_DIR").unwrap_or_else(|| "apps/cloudnotes/dist".into()),
    )
    .canonicalize()?;
    if !dist.join("index.html").is_file() {
        return Err("build the CloudNotes frontend first".into());
    }
    fs::create_dir_all(&data)?;
    let data = data.canonicalize()?;
    if data.starts_with(&dist) || dist.starts_with(&data) {
        return Err("static files and vault must use separate directories".into());
    }
    if let Some(backup) = env::var_os("CLOUDNOTES_BACKUP_DIR").filter(|v| !v.is_empty()) {
        fs::create_dir_all(&backup)?;
        let backup = fs::canonicalize(backup)?;
        if backup.starts_with(&dist) || dist.starts_with(&backup) {
            return Err("static files and backups must use separate directories".into());
        }
    }
    // One writer per vault, even if multiple containers mount the same volume.
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join(".server.lock"))?;
    lock.try_lock()
        .map_err(|_| "cannot lock data directory (another server running?)")?;
    let password = if data.join(accounts::FILE).try_exists()? {
        None
    } else {
        Some(secret("CLOUDNOTES_PASSWORD")?)
    };
    let secure = env::var("CLOUDNOTES_SECURE_COOKIE")
        .unwrap_or_else(|_| "false".into())
        .parse()?;
    let server = session::Server::open(
        &data,
        *key,
        password.as_ref().map(|v| v.trim_end_matches(['\r', '\n'])),
        secure,
    )?;
    drop(password);
    drop(key);
    let state = Arc::new(Mutex::new(server));
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("CloudNotes listening on {}", listener.local_addr()?);
    let timer = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let mut server = timer.clone().lock_owned().await;
            if tokio::task::spawn_blocking(move || {
                server.expire();
                server.backups.tick();
            })
            .await
            .is_err()
            {
                eprintln!("CloudNotes maintenance interrupted");
            }
        }
    });
    axum::serve(
        listener,
        http::router(state, dist).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("register SIGTERM");
        tokio::select! {
            _ = term.recv() => (),
            _ = tokio::signal::ctrl_c() => (),
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
