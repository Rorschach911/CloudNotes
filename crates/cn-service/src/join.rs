//! Native-only onboarding of an existing WebDAV/S3 workspace.
//! Only the provider credentials enter the transport. The remote vault
//! password opens the encrypted key locally and is never persisted.

use std::{fs, sync::Arc};

use cn_core::{AppError, AppResult, KeyMode, SyncConfigInput, SyncProviderKind, SyncReport};
use cn_crypto::VaultMeta;
use cn_security::SecurityGuard;
use cn_storage::{ensure_workspace_layout, VaultDb};
use cn_sync::{RemoteLayout, SyncEngine, SyncEngineOptions, SyncTransport};
use zeroize::Zeroizing;

use crate::{restore::validate_external_meta, AppCoreService};

impl AppCoreService {
    pub async fn join_cloud_workspace(
        &self,
        input: &SyncConfigInput,
        password: &str,
    ) -> AppResult<SyncReport> {
        self.security.require_unlocked()?;
        let transport = cn_sync::build_transport(input)?;
        self.join_with_transport(input, password, transport).await
    }

    async fn join_with_transport(
        &self,
        input: &SyncConfigInput,
        password: &str,
        transport: Arc<dyn SyncTransport>,
    ) -> AppResult<SyncReport> {
        let master = self.security.get_cached_master_password()?;
        let id = &input.workspace_id;
        if id.len() != 26
            || !id
                .bytes()
                .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b))
            || input.provider == SyncProviderKind::None
            || input.prefix.as_deref().is_some_and(|prefix| {
                prefix.contains('\\') || prefix.split('/').any(|s| s.trim() == "..")
            })
            || password.is_empty()
        {
            return Err(AppError::InvalidInput(
                "请检查原工作空间 ID、目录和密码".into(),
            ));
        }
        self.check_vault_destination(id)?;
        let layout = RemoteLayout::new(id, input.prefix.as_deref())?;
        let path = layout.vault_meta_path();
        let missing = || {
            AppError::NotFound(
                "找不到 vault.meta，请检查原工作空间 ID、服务地址和远端目录前缀".into(),
            )
        };
        const META_LIMIT: u64 = 64 * 1024;
        let invalid =
            || AppError::InvalidInput("云端 vault.meta 无效或与工作空间 ID 不匹配".into());
        if transport
            .head_object(&path)
            .await?
            .ok_or_else(missing)?
            .size
            > META_LIMIT
        {
            return Err(invalid());
        }
        let raw = transport.get_object(&path).await?.ok_or_else(missing)?;
        if raw.len() > META_LIMIT as usize {
            return Err(invalid());
        }
        let meta: VaultMeta = serde_json::from_slice(&raw).map_err(|_| invalid())?;
        if meta.workspace_id != *id {
            return Err(invalid());
        }
        validate_external_meta(&meta)?;
        self.security.require_unlocked()?;
        let keys = Arc::new(crate::restore::unlock_source(&meta, password).map_err(|_| {
            AppError::InvalidInput(
                "无法解锁云端工作空间，请使用来源库完整的 24 词、旧版主密码或独立密码".into(),
            )
        })?);

        let root = self.data_dir.join("workspaces");
        fs::create_dir_all(&root)?;
        let staging = tempfile::tempdir_in(&root)?;
        let dir = staging.path().join("vault");
        ensure_workspace_layout(&dir)?;
        let db = VaultDb::open(dir.join("vault.db"), id, &keys.db_key)?;
        let engine = SyncEngine::new(
            id,
            &dir,
            self.hlc_clock.device_id(),
            Arc::clone(&keys),
            transport,
            SyncEngineOptions {
                prefix: input.prefix.clone(),
                lazy_attachments: input.lazy_attachments,
                wifi_only_attachments: input.wifi_only_attachments,
                auto_snapshot_every_packs: None,
            },
        )?;
        let report = engine.join_remote(&db, &self.hlc_clock).await?;
        drop(engine);
        self.security.require_unlocked()?;
        db.verify_backup_db()?;
        db.get_workspace_profile()?;
        db.get_page_tree()?;
        cn_sync::save_sync_config(&db, &keys, input)?;
        drop(db);

        let recovery = Zeroizing::new(
            self.load_recovery_words_with_password(&master)
                .ok_or_else(|| AppError::InvalidInput("请重新解锁本机保险库".into()))?,
        );
        let local_password = match meta.key_mode {
            KeyMode::SharedMaster => master.as_str(),
            KeyMode::IndependentPassword => password,
        };
        let local = VaultMeta::wrap_existing_keys(
            id,
            meta.key_mode,
            local_password,
            &recovery,
            self.kdf_override.clone(),
            &keys,
        )?;
        local.save_atomic(dir.join("vault.meta"))?;
        let keys = Arc::try_unwrap(keys)
            .map_err(|_| AppError::StorageError("工作空间仍在使用，请重新加入".into()))?;
        self.publish_staged_vault(&dir, &local, keys, &master, input.provider)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests;
