use std::io::{Cursor, Read, Seek, SeekFrom};
use std::time::Instant;

use cn_core::{AppError, KeyMode};
use cn_crypto::{
    decrypt_aead, decrypt_aead_packed, decrypt_blob_all, decrypt_blob_file_all,
    decrypt_blob_http_range, decrypt_blob_range, decrypt_blob_range_reader, derive_kek_password,
    encrypt_aead, encrypt_aead_packed, encrypt_blob_bytes, encrypt_blob_file,
    generate_random_key_32, generate_recovery_challenge_indices, generate_recovery_words,
    hmac_sha256, read_blob_header, secure_wipe_dir, secure_wipe_file, validate_recovery_words,
    verify_hmac_sha256, verify_recovery_challenge, BlobHeader, KdfParams, VaultKeys, VaultMeta,
    CNBLOB_DEFAULT_CHUNK_EXP, CNBLOB_DEFAULT_CHUNK_SIZE, CNBLOB_DEFAULT_ENC_CHUNK_SIZE,
    CNBLOB_HEADER_SIZE, CNBLOB_MAGIC, DEFAULT_M_COST_KIB, DEFAULT_P_COST, DEFAULT_T_COST,
};
use sha2::{Digest, Sha256};

#[test]
fn production_argon2id_defaults_and_derivation() {
    let params = KdfParams::default_with_random_salt();
    assert_eq!(params.algorithm, "argon2id");
    assert_eq!(params.version, 19);
    assert_eq!(params.m_cost_kib, DEFAULT_M_COST_KIB);
    assert_eq!(params.t_cost, DEFAULT_T_COST);
    assert_eq!(params.p_cost, DEFAULT_P_COST);
    assert_eq!(params.salt_bytes().unwrap().len(), 32);

    let kek1 = derive_kek_password(b"correct-horse-battery-staple", &params).unwrap();
    let kek2 = derive_kek_password(b"correct-horse-battery-staple", &params).unwrap();
    let kek_wrong = derive_kek_password(b"wrong-password", &params).unwrap();

    assert_eq!(*kek1, *kek2);
    assert_ne!(*kek1, *kek_wrong);
}

#[test]
fn recovery_kit_24_words_roundtrip_and_validation() {
    let words = generate_recovery_words().unwrap();
    assert_eq!(words.len(), 24);

    let entropy = validate_recovery_words(&words).unwrap();
    // Case/whitespace normalization
    let messy: Vec<String> = words
        .iter()
        .map(|w| format!("  {} ", w.to_uppercase()))
        .collect();
    assert_eq!(*validate_recovery_words(&messy).unwrap(), *entropy);

    // Challenge verification
    let indices = generate_recovery_challenge_indices(3);
    assert_eq!(indices.len(), 3);
    let answers: Vec<(usize, String)> = indices
        .iter()
        .map(|&i| (i, words[i].to_uppercase()))
        .collect();
    assert!(verify_recovery_challenge(&words, &answers));

    // Invalid word count rejected
    assert!(matches!(
        validate_recovery_words(&words[..12]),
        Err(AppError::InvalidInput(_))
    ));

    // Corrupted word rejected
    let mut bad = words.clone();
    bad[0] = "notabip39wordxyz".to_string();
    assert!(matches!(
        validate_recovery_words(&bad),
        Err(AppError::InvalidInput(_))
    ));
}

#[test]
fn vault_meta_json_schema_aad_binding_atomic_save_and_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let meta_path = dir.path().join("vault.meta");
    let words = generate_recovery_words().unwrap();
    let ws_id = "01JFT8X9K2M4N6P8Q0R2S4T6V8";

    let (meta, keys) = VaultMeta::create_new(
        ws_id,
        KeyMode::SharedMaster,
        "InitialMasterPass!2026",
        &words,
        Some(KdfParams::fast_for_tests()),
    )
    .unwrap();

    // Verify exact DESIGN-03 §3.1 JSON keys
    let json_val = serde_json::to_value(&meta).unwrap();
    assert_eq!(json_val["format_version"], 1);
    assert_eq!(json_val["workspace_id"], ws_id);
    assert_eq!(json_val["key_mode"], "shared_master");
    assert_eq!(json_val["cipher_suite"], "AES-256-GCM");
    assert!(json_val.get("kdf").is_some());
    assert!(json_val.get("wrapped_dek_password").is_some());
    assert!(json_val.get("wrapped_dek_recovery").is_some());
    assert!(json_val.get("created_at").is_some());
    assert!(json_val.get("password_rotated_at").is_some());
    assert!(json_val.get("recovery_salt_b64").is_none());

    // Atomic save + reload + atomic overwrite (Windows MoveFileExW replace test)
    meta.save_atomic(&meta_path).unwrap();
    assert!(!dir.path().join("vault.meta.tmp").exists());
    let loaded = VaultMeta::load(&meta_path).unwrap();
    assert_eq!(loaded, meta);

    // Password unlock & recovery unlock produce identical VaultKeys
    let unlocked_pw = loaded.unlock_with_password("InitialMasterPass!2026").unwrap();
    let unlocked_rk = loaded.unlock_with_recovery(&words).unwrap();
    assert_eq!(unlocked_pw.dek, keys.dek);
    assert_eq!(unlocked_rk.dek, keys.dek);
    assert_eq!(unlocked_pw.db_key_hex().len(), 64);
    assert!(unlocked_pw
        .db_key_hex()
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    // Domain-separated subkeys are all distinct and Debug output is redacted
    assert_ne!(keys.dek, keys.db_key);
    assert_ne!(keys.db_key, keys.blob_master_key);
    assert_ne!(keys.blob_master_key, keys.sync_key);
    assert_ne!(keys.sync_key, keys.node_wrap_key);
    assert_ne!(
        *keys.derive_file_key("blob-a").unwrap(),
        *keys.derive_file_key("blob-b").unwrap()
    );
    let dbg = format!("{keys:?}");
    assert!(dbg.contains("[REDACTED]"));
    assert!(!dbg.contains(&*keys.db_key_hex()));

    // Strict AAD binding: tampering workspace_id rejects both password and recovery unlock!
    let mut swapped_ws = loaded.clone();
    swapped_ws.workspace_id = "01OTHERWORKSPACE0000000000".to_string();
    assert!(matches!(
        swapped_ws.unlock_with_password("InitialMasterPass!2026"),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
    assert!(matches!(
        swapped_ws.unlock_with_recovery(&words),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // Instant master password rotation (< 500ms)
    let t0 = Instant::now();
    let rotated = loaded
        .rotate_master_password("InitialMasterPass!2026", "NewStrongPass#2027", None)
        .unwrap();
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(
        elapsed_ms < 500,
        "password rotation took {elapsed_ms}ms, expected <500ms"
    );
    assert_ne!(rotated.kdf.salt_b64, loaded.kdf.salt_b64);

    // Overwrite vault.meta atomically
    rotated.save_atomic(&meta_path).unwrap();
    let reloaded = VaultMeta::load(&meta_path).unwrap();

    // Old password fails, new password succeeds with SAME DEK, AND original 24-word recovery STILL works!
    assert!(matches!(
        reloaded.unlock_with_password("InitialMasterPass!2026"),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
    let keys_after_rot = reloaded.unlock_with_password("NewStrongPass#2027").unwrap();
    assert_eq!(keys_after_rot.dek, keys.dek);
    let keys_from_rk_after_rot = reloaded.unlock_with_recovery(&words).unwrap();
    assert_eq!(keys_from_rk_after_rot.dek, keys.dek);

    // Recovery reset sets a third password and keeps identical DEK
    let (recovered, keys_after_rec) = reloaded
        .reset_password_with_recovery(&words, "RecoveredPass@2028", Some(KdfParams::fast_for_tests()))
        .unwrap();
    assert_eq!(keys_after_rec.dek, keys.dek);
    assert_eq!(
        recovered.unlock_with_password("RecoveredPass@2028").unwrap().dek,
        keys.dek
    );
    assert_eq!(recovered.unlock_with_recovery(&words).unwrap().dek, keys.dek);
}

#[test]
fn cnblob_header_layout_and_tamper_detection() {
    let dek = generate_random_key_32();
    let keys = VaultKeys::from_dek(&dek).unwrap();
    let ws_id = "ws_alpha";
    let blob_id = "blob_001";

    // Test empty (0B), single chunk, exact chunk boundary (64 KiB), and 3-chunk payload
    for &size in &[0usize, 17, CNBLOB_DEFAULT_CHUNK_SIZE, CNBLOB_DEFAULT_CHUNK_SIZE * 2 + 1234] {
        let plain: Vec<u8> = (0..size).map(|i| ((i * 31 + 7) & 0xFF) as u8).collect();
        let enc = encrypt_blob_bytes(&plain, ws_id, blob_id, &keys.blob_master_key).unwrap();

        // Check exact 64-byte header fields
        let mut cursor = Cursor::new(&enc);
        let hdr = read_blob_header(&mut cursor).unwrap();
        assert_eq!(&hdr.raw_header[0..8], CNBLOB_MAGIC);
        assert_eq!(hdr.chunk_exp, CNBLOB_DEFAULT_CHUNK_EXP);
        assert_eq!(hdr.plain_size, size as u64);
        assert_eq!(hdr.raw_header[43..64], [0u8; 21]);
        assert_eq!(enc.len() as u64, hdr.expected_encrypted_size().unwrap());

        let dec = decrypt_blob_all(&enc, ws_id, blob_id, &keys.blob_master_key).unwrap();
        assert_eq!(&*dec, &plain);
    }

    // Build a 3-chunk blob for tamper, truncation, reorder, and context swap tests
    let plain: Vec<u8> = (0..(CNBLOB_DEFAULT_CHUNK_SIZE * 2 + 5000))
        .map(|i| (i % 251) as u8)
        .collect();
    let enc = encrypt_blob_bytes(&plain, ws_id, blob_id, &keys.blob_master_key).unwrap();

    // 1. 1-byte tamper in header (nonce_prefix byte) -> CryptoIntegrityFailed
    let mut tamper_hdr = enc.clone();
    tamper_hdr[12] ^= 0x01;
    assert!(matches!(
        decrypt_blob_all(&tamper_hdr, ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // 2. 1-byte tamper in chunk ciphertext -> CryptoIntegrityFailed
    let mut tamper_ct = enc.clone();
    tamper_ct[CNBLOB_HEADER_SIZE + 100] ^= 0x80;
    assert!(matches!(
        decrypt_blob_all(&tamper_ct, ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // 3. 1-byte tamper in final chunk GCM tag -> CryptoIntegrityFailed
    let mut tamper_tag = enc.clone();
    let last = tamper_tag.len() - 1;
    tamper_tag[last] ^= 0x40;
    assert!(matches!(
        decrypt_blob_all(&tamper_tag, ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // 4. Truncated final chunk (remove 1 byte AND remove entire final chunk) -> CryptoIntegrityFailed
    assert!(matches!(
        decrypt_blob_all(&enc[..enc.len() - 1], ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
    let truncated_to_2_chunks = &enc[..CNBLOB_HEADER_SIZE + 2 * CNBLOB_DEFAULT_ENC_CHUNK_SIZE];
    assert!(matches!(
        decrypt_blob_all(truncated_to_2_chunks, ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // Even if attacker also rewrites header plain_size to match 2 chunks, AAD (`is_final` + header) catches it!
    let mut forged_trunc = truncated_to_2_chunks.to_vec();
    let fake_size = (CNBLOB_DEFAULT_CHUNK_SIZE as u64) * 2;
    forged_trunc[19..27].copy_from_slice(&fake_size.to_le_bytes());
    assert!(matches!(
        decrypt_blob_all(&forged_trunc, ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // 5. Reordered / swapped chunk 0 and chunk 1 -> CryptoIntegrityFailed
    let mut swapped_chunks = enc.clone();
    let c0_start = CNBLOB_HEADER_SIZE;
    let c1_start = CNBLOB_HEADER_SIZE + CNBLOB_DEFAULT_ENC_CHUNK_SIZE;
    let c0 = swapped_chunks[c0_start..c1_start].to_vec();
    let c1 = swapped_chunks[c1_start..c1_start + CNBLOB_DEFAULT_ENC_CHUNK_SIZE].to_vec();
    swapped_chunks[c0_start..c1_start].copy_from_slice(&c1);
    swapped_chunks[c1_start..c1_start + CNBLOB_DEFAULT_ENC_CHUNK_SIZE].copy_from_slice(&c0);
    assert!(matches!(
        decrypt_blob_all(&swapped_chunks, ws_id, blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    // 6. Swapped blob_id or workspace_id -> CryptoIntegrityFailed
    assert!(matches!(
        decrypt_blob_all(&enc, ws_id, "blob_other", &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
    assert!(matches!(
        decrypt_blob_all(&enc, "ws_other", blob_id, &keys.blob_master_key),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
}

/// Wrapper around `Cursor<&[u8]>` that counts total bytes read to prove O(1) seek in `decrypt_blob_range`.
struct CountingReader<'a> {
    inner: Cursor<&'a [u8]>,
    bytes_read: usize,
}

impl<'a> Read for CountingReader<'a> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read += n;
        Ok(n)
    }
}

impl<'a> Seek for CountingReader<'a> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[test]
fn large_10mb_cnblob_random_range_sha256_and_o1_seek() {
    let dir = tempfile::tempdir().unwrap();
    let src_path = dir.path().join("large_video.bin");
    let blob_path = dir.path().join("large_video.cnblob");

    // 10.5 MiB deterministic payload (> 10 MB requirement)
    let plain_len: usize = 10 * 1024 * 1024 + 512 * 1024 + 333;
    let mut plain = vec![0u8; plain_len];
    let mut state: u64 = 0x1234_5678_9ABC_DEF0;
    for chunk in plain.chunks_mut(8) {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let bytes = state.to_le_bytes();
        let n = chunk.len();
        chunk.copy_from_slice(&bytes[..n]);
    }
    let expected_sha256 = hex::encode(Sha256::digest(&plain));
    std::fs::write(&src_path, &plain).unwrap();

    let dek = generate_random_key_32();
    let keys = VaultKeys::from_dek(&dek).unwrap();
    let ws_id = "ws_media";
    let blob_id = "blob_video_10mb";

    let stats = encrypt_blob_file(&src_path, &blob_path, ws_id, blob_id, &keys.blob_master_key).unwrap();
    assert_eq!(stats.plain_size, plain_len as u64);
    assert_eq!(stats.sha256_plain_hex, expected_sha256);

    // Full file decryption matches SHA-256 bit-for-bit
    let full_dec = decrypt_blob_file_all(&blob_path, ws_id, blob_id, &keys.blob_master_key).unwrap();
    assert_eq!(hex::encode(Sha256::digest(&*full_dec)), expected_sha256);

    // Random range decryption across chunk boundaries, middle, start, and tail
    let test_ranges: &[(u64, u64)] = &[
        (0, 128),
        (65_530, 65_550),                     // straddles chunk 0 -> chunk 1 boundary
        (5 * 1024 * 1024 + 17, 5 * 1024 * 1024 + 200_000), // middle of 10MB file
        (9 * 1024 * 1024, 9 * 1024 * 1024 + 1024),         // deep offset single chunk
        (plain_len as u64 - 4096, plain_len as u64),       // tail range
        (0, plain_len as u64),                             // entire range via range API
    ];

    for &(start, end) in test_ranges {
        let range_dec =
            decrypt_blob_range(&blob_path, ws_id, blob_id, &keys.blob_master_key, start, end)
                .unwrap();
        let expected_slice = &plain[start as usize..end as usize];
        assert_eq!(
            Sha256::digest(&*range_dec),
            Sha256::digest(expected_slice),
            "SHA-256 mismatch for range [{start}, {end})"
        );
    }

    // HTTP inclusive range helper test
    let (http_dec, total_sz) = decrypt_blob_http_range(
        &blob_path,
        ws_id,
        blob_id,
        &keys.blob_master_key,
        8 * 1024 * 1024,
        8 * 1024 * 1024 + 999,
    )
    .unwrap();
    assert_eq!(total_sz, plain_len as u64);
    assert_eq!(&*http_dec, &plain[8 * 1024 * 1024..=8 * 1024 * 1024 + 999]);

    // Prove O(1) seek: reading 1 KiB at offset 9 MiB reads ONLY 64B header + 1 encrypted chunk (65,552B)
    let raw_enc = std::fs::read(&blob_path).unwrap();
    let mut counting = CountingReader {
        inner: Cursor::new(&raw_enc),
        bytes_read: 0,
    };
    let slice = decrypt_blob_range_reader(
        &mut counting,
        raw_enc.len() as u64,
        ws_id,
        blob_id,
        &keys.blob_master_key,
        9 * 1024 * 1024,
        9 * 1024 * 1024 + 1024,
    )
    .unwrap();
    assert_eq!(&*slice, &plain[9 * 1024 * 1024..9 * 1024 * 1024 + 1024]);
    assert_eq!(
        counting.bytes_read,
        CNBLOB_HEADER_SIZE + CNBLOB_DEFAULT_ENC_CHUNK_SIZE,
        "expected O(1) seek reading only header + 1 chunk"
    );

    // Ensure BlobHeader::from_bytes rejects bad magic
    let mut bad_hdr = [0u8; CNBLOB_HEADER_SIZE];
    assert!(matches!(
        BlobHeader::from_bytes(&bad_hdr),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
    bad_hdr[0..8].copy_from_slice(CNBLOB_MAGIC);
    assert!(matches!(
        BlobHeader::from_bytes(&bad_hdr),
        Err(AppError::CryptoIntegrityFailed(_))
    ));
}

#[test]
fn aead_hmac_and_secure_wipe() {
    let key = generate_random_key_32();
    let (nonce, ct) = encrypt_aead(&key, b"secret sync bundle", b"cn-v1-pack:001").unwrap();
    let pt = decrypt_aead(&key, &nonce, &ct, b"cn-v1-pack:001").unwrap();
    assert_eq!(&*pt, b"secret sync bundle");
    assert!(matches!(
        decrypt_aead(&key, &nonce, &ct, b"wrong-aad"),
        Err(AppError::CryptoIntegrityFailed(_))
    ));

    let packed = encrypt_aead_packed(&key, b"packed payload", b"aad").unwrap();
    assert_eq!(&*decrypt_aead_packed(&key, &packed, b"aad").unwrap(), b"packed payload");

    let tag = hmac_sha256(&*key, b"meta payload");
    assert!(verify_hmac_sha256(&*key, b"meta payload", &tag));
    assert!(!verify_hmac_sha256(&*key, b"tampered payload", &tag));

    // Secure wipe file & directory (including read-only file)
    let dir = tempfile::tempdir().unwrap();
    let wipe_dir = dir.path().join("temp_external");
    std::fs::create_dir_all(&wipe_dir).unwrap();
    let secret_file = wipe_dir.join("sensitive.pdf");
    std::fs::write(&secret_file, vec![0xAB; 150_000]).unwrap();
    let mut perms = std::fs::metadata(&secret_file).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&secret_file, perms).unwrap();

    secure_wipe_file(&secret_file).unwrap();
    assert!(!secret_file.exists());
    // Idempotent on non-existent file
    secure_wipe_file(&secret_file).unwrap();

    std::fs::write(wipe_dir.join("a.tmp"), b"abc").unwrap();
    secure_wipe_dir(&wipe_dir).unwrap();
    assert!(!wipe_dir.exists());
}
