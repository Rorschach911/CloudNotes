//! A random device-wrapped credential protects shared vaults. Account
//! authentication never supplies it or derives it from the account password.
use super::*;
use cn_core::{InitPinInput, MigratePinInput, RecoverPinInput};

fn internal_credential() -> String {
    let mut value = String::from("Cn1!");
    for byte in cn_crypto::generate_random_key_32().iter() {
        use std::fmt::Write;
        write!(&mut value, "{byte:02x}").unwrap();
    }
    value
}

impl AppCoreService {
    /// Host-only entry point. Never dispatch this from an RPC or IPC command.
    pub fn unlock_after_account_login(&self, account: &str, envelope: &WrappedKey) -> AppResult<()> {
        self.security.unlock_after_account_login(account, envelope, &self.load_all_vault_metas())?;
        let master = self.security.get_cached_master_password()?;
        let _ = self.load_recovery_words_with_password(&master);
        self.after_unlock();
        Ok(())
    }

    pub fn init_pin_security(&self, input: InitPinInput) -> AppResult<InitMasterSecurityResult> {
        self.initialize_security(
            InitMasterSecurityInput {
                master_password: internal_credential(),
                pin_code: Some(input.pin),
                pin_format: Some(PinFormat::Digits6),
                enable_biometric: false,
                enable_keychain: true,
                initial_workspace_name: input.initial_workspace_name,
            },
            true,
        )
    }

    // Internal only. Hosts may derive login proofs after unlocking, but
    // must never return this value through an IPC or HTTP command.
    pub fn recovery_login_proofs(
        &self,
        proof: impl Fn(usize, &str) -> [u8; 32],
    ) -> AppResult<Vec<[u8; 32]>> {
        self.security.require_unlocked()?;
        let words = self.cached_recovery_words.read();
        let words = words
            .as_ref()
            .ok_or_else(|| AppError::StorageError("无法读取恢复套件。".into()))?;
        Ok(words
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| proof(i + 1, w))
            .collect())
    }

    pub fn migrate_pin_security(&self, input: MigratePinInput) -> AppResult<SecurityStatus> {
        if self.get_security_status().pin_only {
            return Err(AppError::InvalidInput("已经完成 PIN 设置。".into()));
        }
        cn_security::validate_pin_format(&input.pin, PinFormat::Digits6)?;
        // Verify the old credential without leaving a partially migrated
        // session unlocked. Rewrap the existing keys, preserving all 24 words.
        let words = self
            .load_recovery_words_with_password(&input.master_password)
            .ok_or_else(|| {
                AppError::InvalidInput(
                    "旧主密码错误或恢复信息不可用，请使用完整的 24 词恢复。".into(),
                )
            })?;
        self.recover_pin(RecoverPinInput {
            mnemonic_words: words,
            pin: input.pin,
        })
    }

    pub fn recover_pin(&self, input: RecoverPinInput) -> AppResult<SecurityStatus> {
        cn_security::validate_pin_format(&input.pin, PinFormat::Digits6)?;
        let metas = self.load_all_vault_metas();
        {
            let registry = self.registry.read();
            if metas.len() != registry.list().len()
                || metas
                    .iter()
                    .zip(registry.list())
                    .any(|(m, e)| m.workspace_id != e.workspace_id || m.key_mode != e.key_mode)
            {
                return Err(AppError::StorageError("工作空间元数据缺失。".into()));
            }
        }
        let credential = Zeroizing::new(internal_credential());
        let words = Zeroizing::new(input.mnemonic_words);
        let (updated, status) = self.security.recover_security(
            &words,
            &credential,
            Some(&input.pin),
            Some(PinFormat::Digits6),
            &metas,
            true,
        )?;
        self.save_vault_metas(&updated)?;
        self.persist_recovery_envelope(&credential, &words)?;
        self.after_unlock();
        Ok(status)
    }

    pub fn change_pin(&self, current_pin: &str, new_pin: &str) -> AppResult<SecurityStatus> {
        self.security.require_unlocked()?;
        let status = self.get_security_status();
        if !status.pin_only {
            return Err(AppError::InvalidInput("请先完成 PIN 迁移。".into()));
        }
        cn_security::validate_pin_format(new_pin, PinFormat::Digits6)?;
        self.unlock_with_pin(current_pin)?;
        self.security
            .update_security_policy(UpdateSecurityPolicyInput {
                policy: status.policy,
                new_pin: Some(new_pin.into()),
                clear_pin: None,
                current_master_password: None,
            })
    }
}
