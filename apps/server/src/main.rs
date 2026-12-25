//! Single-user CloudNotes HTTP host. Desktop and web share the same vault service.
mod http;
mod rpc;
mod session;

use cn_service::AppCoreService;
use sha2::{Digest, Sha256};
use std::{env, error::Error, fs, path::PathBuf, time::Duration};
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
    // One writer per vault, even if multiple containers mount the same volume.
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join(".server.lock"))?;
    lock.try_lock()
        .map_err(|_| "cannot lock data directory (another server running?)")?;
    let password = secret("CLOUDNOTES_PASSWORD")?;
    let password = password.trim_end_matches(['\r', '\n']);
    if password.trim().chars().count() < 16 {
        return Err("CLOUDNOTES_PASSWORD must be at least 16 characters".into());
    }
    let mut key = Zeroizing::new([0u8; 32]);
    hex::decode_to_slice(secret("CLOUDNOTES_KEY")?.trim(), key.as_mut())
        .map_err(|_| "CLOUDNOTES_KEY must contain 64 hex characters")?;
    let secure = env::var("CLOUDNOTES_SECURE_COOKIE")
        .unwrap_or_else(|_| "false".into())
        .parse()?;
    let core = AppCoreService::open_web(data, *key)?;
    let state = session::Server::new(core, Sha256::digest(password).into(), secure);
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("CloudNotes listening on {}", listener.local_addr()?);
    let timer = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            timer.lock().await.expire();
        }
    });
    axum::serve(listener, http::router(state, dist))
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
