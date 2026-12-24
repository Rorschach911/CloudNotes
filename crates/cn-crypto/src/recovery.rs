//! 24-word BIP-39 Offline Recovery Kit generation, validation, and key derivation.

use bip39::{Language, Mnemonic};
use cn_core::{AppError, AppResult};
use rand::rngs::OsRng;
use rand::seq::SliceRandom;
use rand::RngCore;
use zeroize::Zeroizing;

use crate::kdf::{derive_kek_from_recovery_entropy, SALT_LEN};

pub const RECOVERY_WORD_COUNT: usize = 24;

/// Generate a fresh 24-word English BIP-39 recovery mnemonic (256-bit entropy).
pub fn generate_recovery_words() -> AppResult<Vec<String>> {
    let mut entropy = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *entropy);
    let mnemonic = Mnemonic::from_entropy_in(Language::English, &*entropy).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("failed to generate BIP-39 mnemonic: {e}"))
    })?;
    let words: Vec<String> = mnemonic.words().map(ToOwned::to_owned).collect();
    if words.len() != RECOVERY_WORD_COUNT {
        return Err(AppError::CryptoIntegrityFailed(format!(
            "unexpected recovery word count: {}",
            words.len()
        )));
    }
    Ok(words)
}

/// Validate a 24-word English BIP-39 recovery phrase and extract its 256-bit entropy.
pub fn validate_recovery_words(words: &[String]) -> AppResult<Zeroizing<[u8; 32]>> {
    if words.len() != RECOVERY_WORD_COUNT {
        return Err(AppError::InvalidInput(format!(
            "recovery kit must contain exactly {RECOVERY_WORD_COUNT} words, got {}",
            words.len()
        )));
    }

    let normalized = Zeroizing::new(
        words
            .iter()
            .map(|w| w.trim().to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" "),
    );

    let mnemonic = Mnemonic::parse_in_normalized(Language::English, &normalized).map_err(|e| {
        AppError::InvalidInput(format!("invalid BIP-39 recovery phrase: {e}"))
    })?;

    let raw_entropy = Zeroizing::new(mnemonic.to_entropy());
    let entropy_arr: [u8; 32] = raw_entropy.as_slice().try_into().map_err(|_| {
        AppError::InvalidInput("recovery phrase does not carry 256-bit entropy".to_string())
    })?;
    Ok(Zeroizing::new(entropy_arr))
}

/// Derive `KEK_recovery` from 24 English BIP-39 words and a 32-byte vault salt via HKDF-SHA256.
pub fn derive_recovery_kek(
    words: &[String],
    salt: &[u8; SALT_LEN],
) -> AppResult<Zeroizing<[u8; 32]>> {
    let entropy = validate_recovery_words(words)?;
    derive_kek_from_recovery_entropy(&entropy, salt)
}

/// Pick `count` distinct sorted 0-based word indices (in `0..24`) for onboarding verification.
pub fn generate_recovery_challenge_indices(count: usize) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..RECOVERY_WORD_COUNT).collect();
    indices.shuffle(&mut OsRng);
    indices.truncate(count.min(RECOVERY_WORD_COUNT));
    indices.sort_unstable();
    indices
}

/// Verify user-submitted challenge answers `(zero_based_index, word)` against the recovery words.
pub fn verify_recovery_challenge(words: &[String], answers: &[(usize, String)]) -> bool {
    if words.len() != RECOVERY_WORD_COUNT || answers.is_empty() {
        return false;
    }
    answers.iter().all(|(idx, answer)| {
        words
            .get(*idx)
            .map(|expected| expected.trim().eq_ignore_ascii_case(answer.trim()))
            .unwrap_or(false)
    })
}
