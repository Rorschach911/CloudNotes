//! `.cnblob` Streaming Chunked AEAD Attachment Container (DESIGN-03 §3.3).
//!
//! Binary layout:
//! - Fixed 64-byte header:
//!   - `[0..8]`:   Magic `b"CNBLOB\x01\x00"` (8 bytes)
//!   - `[8..10]`:  Ver/Alg `[0x01, 0x01]` (2 bytes: format v1, AES-256-GCM)
//!   - `[10]`:     ChunkExp `16u8` (1 byte => 2^16 = 65,536 bytes plaintext per chunk)
//!   - `[11..19]`: NoncePrefix (8 random bytes)
//!   - `[19..27]`: PlainSize (u64 little-endian)
//!   - `[27..43]`: BlobContextHash = `SHA256(workspace_id || blob_id)[0..16]` (16 bytes)
//!   - `[43..64]`: Reserved (21 zero bytes)
//! - Sequence of encrypted chunks `0..total_chunks`:
//!   - Nonce (12B) = `NoncePrefix (8B) || i.to_be_bytes() (4B)`
//!   - AAD (48B)   = `Header[0..43] || i.to_be_bytes() (4B) || is_final_chunk (1B)`
//!   - Each full chunk occupies `65,536 + 16 = 65,552` bytes on disk, enabling O(1) HTTP Range seek.

use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use cn_core::{AppError, AppResult};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::aead::{decrypt_aead, encrypt_aead_with_nonce, AES_GCM_NONCE_LEN, AES_GCM_TAG_LEN};
use crate::keys::derive_file_key;

pub const CNBLOB_MAGIC: &[u8; 8] = b"CNBLOB\x01\x00";
pub const CNBLOB_VER_ALG: [u8; 2] = [0x01, 0x01];
pub const CNBLOB_DEFAULT_CHUNK_EXP: u8 = 16;
pub const CNBLOB_DEFAULT_CHUNK_SIZE: usize = 1 << CNBLOB_DEFAULT_CHUNK_EXP; // 65,536 bytes
pub const CNBLOB_DEFAULT_ENC_CHUNK_SIZE: usize = CNBLOB_DEFAULT_CHUNK_SIZE + AES_GCM_TAG_LEN; // 65,552 bytes
pub const CNBLOB_HEADER_SIZE: usize = 64;
pub const CNBLOB_HEADER_AAD_LEN: usize = 43;
pub const CNBLOB_NONCE_PREFIX_LEN: usize = 8;
pub const CNBLOB_CONTEXT_HASH_LEN: usize = 16;

const MIN_CHUNK_EXP: u8 = 12; // 4 KiB
const MAX_CHUNK_EXP: u8 = 20; // 1 MiB

/// Parsed 64-byte `.cnblob` container header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobHeader {
    pub version: u8,
    pub algorithm: u8,
    pub chunk_exp: u8,
    pub nonce_prefix: [u8; CNBLOB_NONCE_PREFIX_LEN],
    pub plain_size: u64,
    pub blob_context_hash: [u8; CNBLOB_CONTEXT_HASH_LEN],
    pub raw_header: [u8; CNBLOB_HEADER_SIZE],
}

/// Statistics returned by streaming blob encryption helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobEncryptStats {
    pub header: BlobHeader,
    pub plain_size: u64,
    pub encrypted_size: u64,
    pub sha256_plain_hex: String,
}

impl BlobHeader {
    /// Construct a new 64-byte `.cnblob` header with a random 8-byte nonce prefix.
    pub fn new(workspace_id: &str, blob_id: &str, plain_size: u64) -> Self {
        let mut nonce_prefix = [0u8; CNBLOB_NONCE_PREFIX_LEN];
        OsRng.fill_bytes(&mut nonce_prefix);
        let blob_context_hash = compute_blob_context_hash(workspace_id, blob_id);

        let mut raw = [0u8; CNBLOB_HEADER_SIZE];
        raw[0..8].copy_from_slice(CNBLOB_MAGIC);
        raw[8..10].copy_from_slice(&CNBLOB_VER_ALG);
        raw[10] = CNBLOB_DEFAULT_CHUNK_EXP;
        raw[11..19].copy_from_slice(&nonce_prefix);
        raw[19..27].copy_from_slice(&plain_size.to_le_bytes());
        raw[27..43].copy_from_slice(&blob_context_hash);
        // [43..64] remains 21 zero bytes.

        Self {
            version: CNBLOB_VER_ALG[0],
            algorithm: CNBLOB_VER_ALG[1],
            chunk_exp: CNBLOB_DEFAULT_CHUNK_EXP,
            nonce_prefix,
            plain_size,
            blob_context_hash,
            raw_header: raw,
        }
    }

    /// Parse and structurally validate a 64-byte `.cnblob` header.
    pub fn from_bytes(raw: &[u8]) -> AppResult<Self> {
        if raw.len() != CNBLOB_HEADER_SIZE {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "invalid .cnblob header size: expected {CNBLOB_HEADER_SIZE}, got {}",
                raw.len()
            )));
        }
        let mut raw_header = [0u8; CNBLOB_HEADER_SIZE];
        raw_header.copy_from_slice(raw);

        if &raw_header[0..8] != CNBLOB_MAGIC {
            return Err(AppError::CryptoIntegrityFailed(
                "invalid .cnblob magic bytes".to_string(),
            ));
        }
        let ver_alg = [raw_header[8], raw_header[9]];
        if ver_alg != CNBLOB_VER_ALG {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "unsupported .cnblob version/algorithm: {ver_alg:?}"
            )));
        }
        let chunk_exp = raw_header[10];
        if !(MIN_CHUNK_EXP..=MAX_CHUNK_EXP).contains(&chunk_exp) {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "invalid .cnblob chunk_exp: {chunk_exp}"
            )));
        }
        if raw_header[43..64].iter().any(|&b| b != 0) {
            return Err(AppError::CryptoIntegrityFailed(
                "non-zero reserved bytes in .cnblob header".to_string(),
            ));
        }

        let mut nonce_prefix = [0u8; CNBLOB_NONCE_PREFIX_LEN];
        nonce_prefix.copy_from_slice(&raw_header[11..19]);

        let plain_size = u64::from_le_bytes(raw_header[19..27].try_into().unwrap());

        let mut blob_context_hash = [0u8; CNBLOB_CONTEXT_HASH_LEN];
        blob_context_hash.copy_from_slice(&raw_header[27..43]);

        let header = Self {
            version: ver_alg[0],
            algorithm: ver_alg[1],
            chunk_exp,
            nonce_prefix,
            plain_size,
            blob_context_hash,
            raw_header,
        };

        // Ensure chunk index never overflows u32 (max 2^32 chunks).
        let total = header.total_chunks();
        if total > (u32::MAX as u64) + 1 {
            return Err(AppError::CryptoIntegrityFailed(
                ".cnblob exceeds maximum supported chunk count".to_string(),
            ));
        }
        Ok(header)
    }

    /// Plaintext chunk size in bytes (default 65,536).
    pub fn chunk_size(&self) -> usize {
        1usize << self.chunk_exp
    }

    /// Encrypted chunk stride in bytes (default 65,552).
    pub fn encrypted_chunk_stride(&self) -> u64 {
        (self.chunk_size() + AES_GCM_TAG_LEN) as u64
    }

    /// Total number of authenticated chunks.
    /// Empty files (`plain_size == 0`) still carry 1 authenticated 0-byte final chunk.
    pub fn total_chunks(&self) -> u64 {
        if self.plain_size == 0 {
            1
        } else {
            self.plain_size.div_ceil(self.chunk_size() as u64)
        }
    }

    /// Exact expected `.cnblob` total file size in bytes.
    pub fn expected_encrypted_size(&self) -> AppResult<u64> {
        let tags_total = self
            .total_chunks()
            .checked_mul(AES_GCM_TAG_LEN as u64)
            .ok_or_else(|| AppError::CryptoIntegrityFailed("blob size overflow".to_string()))?;
        (CNBLOB_HEADER_SIZE as u64)
            .checked_add(self.plain_size)
            .and_then(|v| v.checked_add(tags_total))
            .ok_or_else(|| AppError::CryptoIntegrityFailed("blob size overflow".to_string()))
    }

    /// Verify that this header is bound to `(workspace_id, blob_id)`.
    pub fn verify_context(&self, workspace_id: &str, blob_id: &str) -> AppResult<()> {
        let expected = compute_blob_context_hash(workspace_id, blob_id);
        if !bool::from(self.blob_context_hash.ct_eq(&expected)) {
            return Err(AppError::CryptoIntegrityFailed(
                ".cnblob context mismatch (workspace_id or blob_id swapped)".to_string(),
            ));
        }
        Ok(())
    }

    /// Compute physical file offset for chunk `chunk_idx`.
    pub fn chunk_file_offset(&self, chunk_idx: u64) -> AppResult<u64> {
        chunk_idx
            .checked_mul(self.encrypted_chunk_stride())
            .and_then(|off| off.checked_add(CNBLOB_HEADER_SIZE as u64))
            .ok_or_else(|| AppError::CryptoIntegrityFailed("chunk offset overflow".to_string()))
    }

    /// Expected plaintext length for chunk `chunk_idx`.
    pub fn chunk_plain_len(&self, chunk_idx: u64) -> AppResult<usize> {
        let total = self.total_chunks();
        if chunk_idx >= total {
            return Err(AppError::CryptoIntegrityFailed(format!(
                "chunk index {chunk_idx} out of bounds (total {total})"
            )));
        }
        if self.plain_size == 0 {
            return Ok(0);
        }
        let chunk_sz = self.chunk_size() as u64;
        if chunk_idx + 1 < total {
            Ok(self.chunk_size())
        } else {
            let consumed = chunk_idx * chunk_sz;
            Ok((self.plain_size - consumed) as usize)
        }
    }

    fn chunk_nonce(&self, chunk_idx: u32) -> [u8; AES_GCM_NONCE_LEN] {
        let mut nonce = [0u8; AES_GCM_NONCE_LEN];
        nonce[0..8].copy_from_slice(&self.nonce_prefix);
        nonce[8..12].copy_from_slice(&chunk_idx.to_be_bytes());
        nonce
    }

    fn chunk_aad(&self, chunk_idx: u32, is_final: bool) -> [u8; CNBLOB_HEADER_AAD_LEN + 4 + 1] {
        let mut aad = [0u8; CNBLOB_HEADER_AAD_LEN + 4 + 1];
        aad[0..CNBLOB_HEADER_AAD_LEN].copy_from_slice(&self.raw_header[0..CNBLOB_HEADER_AAD_LEN]);
        aad[CNBLOB_HEADER_AAD_LEN..CNBLOB_HEADER_AAD_LEN + 4]
            .copy_from_slice(&chunk_idx.to_be_bytes());
        aad[CNBLOB_HEADER_AAD_LEN + 4] = u8::from(is_final);
        aad
    }
}

/// Compute `SHA256(workspace_id || blob_id)[0..16]`.
pub fn compute_blob_context_hash(
    workspace_id: &str,
    blob_id: &str,
) -> [u8; CNBLOB_CONTEXT_HASH_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(workspace_id.as_bytes());
    hasher.update(blob_id.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; CNBLOB_CONTEXT_HASH_LEN];
    out.copy_from_slice(&digest[..CNBLOB_CONTEXT_HASH_LEN]);
    out
}

/// Read and validate the 64-byte `.cnblob` header from any reader.
pub fn read_blob_header<R: Read>(reader: &mut R) -> AppResult<BlobHeader> {
    let mut buf = [0u8; CNBLOB_HEADER_SIZE];
    reader.read_exact(&mut buf).map_err(|e| {
        AppError::CryptoIntegrityFailed(format!("truncated .cnblob header: {e}"))
    })?;
    BlobHeader::from_bytes(&buf)
}

/// Read and validate the 64-byte `.cnblob` header from a file path.
pub fn read_blob_header_from_file(path: impl AsRef<Path>) -> AppResult<BlobHeader> {
    let mut file = File::open(path)?;
    read_blob_header(&mut file)
}

/// Stream-encrypt from `reader` into `writer` as a `.cnblob` container.
///
/// `plain_size` must match the exact number of bytes produced by `reader`.
pub fn encrypt_blob_reader<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    plain_size: u64,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
) -> AppResult<BlobEncryptStats> {
    let header = BlobHeader::new(workspace_id, blob_id, plain_size);
    let file_key = derive_file_key(blob_master_key, blob_id)?;

    writer.write_all(&header.raw_header)?;
    let mut encrypted_size = CNBLOB_HEADER_SIZE as u64;
    let mut plain_hasher = Sha256::new();

    let total_chunks = header.total_chunks();
    let chunk_size = header.chunk_size();
    let mut buf = Zeroizing::new(vec![0u8; chunk_size]);

    if plain_size == 0 {
        let nonce = header.chunk_nonce(0);
        let aad = header.chunk_aad(0, true);
        let ct = encrypt_aead_with_nonce(&file_key, &nonce, &[], &aad)?;
        writer.write_all(&ct)?;
        encrypted_size += ct.len() as u64;
    } else {
        let mut remaining = plain_size;
        for chunk_idx in 0..total_chunks {
            let want = remaining.min(chunk_size as u64) as usize;
            read_exact_buf(reader, &mut buf[..want]).map_err(|e| {
                AppError::IoError(format!(
                    "source stream ended before declared plain_size ({plain_size}): {e}"
                ))
            })?;
            plain_hasher.update(&buf[..want]);

            let is_final = chunk_idx + 1 == total_chunks;
            let idx_u32 = u32::try_from(chunk_idx).map_err(|_| {
                AppError::CryptoIntegrityFailed("chunk index exceeds u32".to_string())
            })?;
            let nonce = header.chunk_nonce(idx_u32);
            let aad = header.chunk_aad(idx_u32, is_final);
            let ct = encrypt_aead_with_nonce(&file_key, &nonce, &buf[..want], &aad)?;
            writer.write_all(&ct)?;
            encrypted_size += ct.len() as u64;
            remaining -= want as u64;
        }

        // Verify the reader does not contain unexpected trailing bytes beyond `plain_size`.
        let mut probe = [0u8; 1];
        if reader.read(&mut probe)? != 0 {
            return Err(AppError::InvalidInput(
                "source stream had more bytes than declared plain_size".to_string(),
            ));
        }
    }

    let sha256_plain_hex = hex::encode(plain_hasher.finalize());
    Ok(BlobEncryptStats {
        header,
        plain_size,
        encrypted_size,
        sha256_plain_hex,
    })
}

/// Encrypt an in-memory byte slice into a `.cnblob` byte vector.
pub fn encrypt_blob_bytes(
    plaintext: &[u8],
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
) -> AppResult<Vec<u8>> {
    let mut cursor = Cursor::new(plaintext);
    let est_chunks = if plaintext.is_empty() {
        1
    } else {
        plaintext.len().div_ceil(CNBLOB_DEFAULT_CHUNK_SIZE)
    };
    let mut out = Vec::with_capacity(CNBLOB_HEADER_SIZE + plaintext.len() + est_chunks * AES_GCM_TAG_LEN);
    encrypt_blob_reader(
        &mut cursor,
        &mut out,
        plaintext.len() as u64,
        workspace_id,
        blob_id,
        blob_master_key,
    )?;
    Ok(out)
}

/// Stream-encrypt a source file on disk to a `.cnblob` file atomically (via `.tmp` + `sync_all` + rename).
pub fn encrypt_blob_file(
    src_path: impl AsRef<Path>,
    dst_path: impl AsRef<Path>,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
) -> AppResult<BlobEncryptStats> {
    let src_path = src_path.as_ref();
    let dst_path = dst_path.as_ref();
    let plain_size = fs::metadata(src_path)?.len();

    if let Some(parent) = dst_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut tmp_os = dst_path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp_path = std::path::PathBuf::from(tmp_os);

    let stats = {
        let mut src = File::open(src_path)?;
        let mut dst = File::create(&tmp_path)?;
        let res = encrypt_blob_reader(
            &mut src,
            &mut dst,
            plain_size,
            workspace_id,
            blob_id,
            blob_master_key,
        );
        match res {
            Ok(stats) => {
                dst.sync_all()?;
                stats
            }
            Err(err) => {
                drop(dst);
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        }
    };

    if let Err(err) = fs::rename(&tmp_path, dst_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::IoError(format!(
            "failed to rename encrypted blob {} -> {}: {err}",
            tmp_path.display(),
            dst_path.display()
        )));
    }
    Ok(stats)
}

/// Decrypt an entire `.cnblob` byte slice in memory, verifying every chunk and exact length.
pub fn decrypt_blob_all(
    encrypted: &[u8],
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
) -> AppResult<Zeroizing<Vec<u8>>> {
    let total_len = encrypted.len() as u64;
    let mut cursor = Cursor::new(encrypted);
    decrypt_blob_reader_all(&mut cursor, total_len, workspace_id, blob_id, blob_master_key)
}

/// Decrypt an entire `.cnblob` file from disk, verifying every chunk and exact file length.
pub fn decrypt_blob_file_all(
    path: impl AsRef<Path>,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
) -> AppResult<Zeroizing<Vec<u8>>> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    decrypt_blob_reader_all(&mut file, total_len, workspace_id, blob_id, blob_master_key)
}

/// Decrypt all chunks from a reader whose total length is `encrypted_len`.
pub fn decrypt_blob_reader_all<R: Read>(
    reader: &mut R,
    encrypted_len: u64,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
) -> AppResult<Zeroizing<Vec<u8>>> {
    let header = read_blob_header(reader)?;
    header.verify_context(workspace_id, blob_id)?;

    let expected_size = header.expected_encrypted_size()?;
    if encrypted_len != expected_size {
        return Err(AppError::CryptoIntegrityFailed(format!(
            ".cnblob size mismatch: expected {expected_size} bytes, got {encrypted_len} bytes"
        )));
    }

    let file_key = derive_file_key(blob_master_key, blob_id)?;
    let total_chunks = header.total_chunks();
    let mut plaintext = Zeroizing::new(Vec::with_capacity(header.plain_size as usize));
    let mut ct_buf = vec![0u8; header.chunk_size() + AES_GCM_TAG_LEN];

    for chunk_idx in 0..total_chunks {
        let plain_len = header.chunk_plain_len(chunk_idx)?;
        let ct_len = plain_len + AES_GCM_TAG_LEN;
        read_exact_buf(reader, &mut ct_buf[..ct_len]).map_err(|e| {
            AppError::CryptoIntegrityFailed(format!(
                "truncated .cnblob chunk {chunk_idx}: {e}"
            ))
        })?;

        let idx_u32 = u32::try_from(chunk_idx).map_err(|_| {
            AppError::CryptoIntegrityFailed("chunk index exceeds u32".to_string())
        })?;
        let is_final = chunk_idx + 1 == total_chunks;
        let nonce = header.chunk_nonce(idx_u32);
        let aad = header.chunk_aad(idx_u32, is_final);

        let chunk_plain = decrypt_aead(&file_key, &nonce, &ct_buf[..ct_len], &aad)?;
        plaintext.extend_from_slice(&chunk_plain);
    }

    Ok(plaintext)
}

/// O(1) random-access range decryption of a `.cnblob` file on disk.
///
/// Uses half-open byte range `[start, end)` (`0 <= start <= end <= plain_size`).
/// Seeks directly to `64 + start_chunk * (chunk_size + 16)` without reading preceding chunks.
pub fn decrypt_blob_range(
    path: impl AsRef<Path>,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
    start: u64,
    end: u64,
) -> AppResult<Zeroizing<Vec<u8>>> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    decrypt_blob_range_reader(
        &mut file,
        file_len,
        workspace_id,
        blob_id,
        blob_master_key,
        start,
        end,
    )
}

/// Convenience wrapper for HTTP `Range: bytes=start-end_inclusive` (inclusive endpoints `[start, end_inclusive]`).
/// Automatically clamps `end_inclusive` to `plain_size - 1` when `plain_size > 0`.
pub fn decrypt_blob_http_range(
    path: impl AsRef<Path>,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
    start: u64,
    end_inclusive: u64,
) -> AppResult<(Zeroizing<Vec<u8>>, u64)> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let header = read_blob_header(&mut file)?;
    header.verify_context(workspace_id, blob_id)?;

    if header.plain_size == 0 {
        if start == 0 {
            // Still authenticate chunk 0 so tampering is never ignored.
            let _ = decrypt_blob_range_reader(
                &mut file,
                file_len,
                workspace_id,
                blob_id,
                blob_master_key,
                0,
                0,
            )?;
            return Ok((Zeroizing::new(Vec::new()), 0));
        }
        return Err(AppError::InvalidInput("range start out of bounds".to_string()));
    }
    if start >= header.plain_size || start > end_inclusive {
        return Err(AppError::InvalidInput(format!(
            "invalid HTTP byte range {start}-{end_inclusive} for size {}",
            header.plain_size
        )));
    }
    let end_exclusive = end_inclusive
        .saturating_add(1)
        .min(header.plain_size);
    file.seek(SeekFrom::Start(0))?;
    let bytes = decrypt_blob_range_reader(
        &mut file,
        file_len,
        workspace_id,
        blob_id,
        blob_master_key,
        start,
        end_exclusive,
    )?;
    Ok((bytes, header.plain_size))
}

/// O(1) seekable range decryption over any `Read + Seek` stream for `[start, end)`.
pub fn decrypt_blob_range_reader<R: Read + Seek>(
    reader: &mut R,
    encrypted_len: u64,
    workspace_id: &str,
    blob_id: &str,
    blob_master_key: &[u8; 32],
    start: u64,
    end: u64,
) -> AppResult<Zeroizing<Vec<u8>>> {
    reader.seek(SeekFrom::Start(0))?;
    let header = read_blob_header(reader)?;
    header.verify_context(workspace_id, blob_id)?;

    let expected_size = header.expected_encrypted_size()?;
    if encrypted_len != expected_size {
        return Err(AppError::CryptoIntegrityFailed(format!(
            ".cnblob size mismatch: expected {expected_size} bytes, got {encrypted_len} bytes"
        )));
    }

    if start > end || end > header.plain_size {
        return Err(AppError::InvalidInput(format!(
            "range [{start}, {end}) out of bounds for plain_size {}",
            header.plain_size
        )));
    }

    let file_key = derive_file_key(blob_master_key, blob_id)?;
    let total_chunks = header.total_chunks();

    if start == end {
        // For empty blobs, still authenticate chunk 0.
        if header.plain_size == 0 {
            let mut tag = [0u8; AES_GCM_TAG_LEN];
            read_exact_buf(reader, &mut tag).map_err(|e| {
                AppError::CryptoIntegrityFailed(format!("truncated empty .cnblob: {e}"))
            })?;
            let nonce = header.chunk_nonce(0);
            let aad = header.chunk_aad(0, true);
            let _ = decrypt_aead(&file_key, &nonce, &tag, &aad)?;
        }
        return Ok(Zeroizing::new(Vec::new()));
    }

    let chunk_size = header.chunk_size() as u64;
    let start_chunk = start / chunk_size;
    let end_chunk = (end - 1) / chunk_size;

    let seek_offset = header.chunk_file_offset(start_chunk)?;
    reader.seek(SeekFrom::Start(seek_offset))?;

    let mut result = Zeroizing::new(Vec::with_capacity((end - start) as usize));
    let mut ct_buf = vec![0u8; header.chunk_size() + AES_GCM_TAG_LEN];

    for chunk_idx in start_chunk..=end_chunk {
        let plain_len = header.chunk_plain_len(chunk_idx)?;
        let ct_len = plain_len + AES_GCM_TAG_LEN;
        read_exact_buf(reader, &mut ct_buf[..ct_len]).map_err(|e| {
            AppError::CryptoIntegrityFailed(format!(
                "truncated .cnblob chunk {chunk_idx}: {e}"
            ))
        })?;

        let idx_u32 = u32::try_from(chunk_idx).map_err(|_| {
            AppError::CryptoIntegrityFailed("chunk index exceeds u32".to_string())
        })?;
        let is_final = chunk_idx + 1 == total_chunks;
        let nonce = header.chunk_nonce(idx_u32);
        let aad = header.chunk_aad(idx_u32, is_final);

        let chunk_plain = decrypt_aead(&file_key, &nonce, &ct_buf[..ct_len], &aad)?;

        let chunk_start_byte = chunk_idx * chunk_size;
        let slice_start = start.saturating_sub(chunk_start_byte) as usize;
        let slice_end = (end - chunk_start_byte).min(plain_len as u64) as usize;
        result.extend_from_slice(&chunk_plain[slice_start..slice_end]);
    }

    Ok(result)
}

fn read_exact_buf<R: Read>(reader: &mut R, mut buf: &mut [u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        match reader.read(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "unexpected EOF",
                ));
            }
            Ok(n) => buf = &mut buf[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
