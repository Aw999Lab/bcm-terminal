use crate::{SecretCipher, StorageError};
use zeroize::Zeroizing;

pub struct DpapiCipher;

#[cfg(windows)]
impl SecretCipher for DpapiCipher {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
        use std::ptr;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        let len = u32::try_from(plaintext.len()).map_err(|_| StorageError::SecretEncryptFailed)?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: if plaintext.is_empty() {
                ptr::null_mut()
            } else {
                plaintext.as_ptr() as *mut u8
            },
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        // SAFETY: `in_blob` points to valid `plaintext` slice for duration of FFI call;
        // Windows allocates `out_blob.pbData` via LocalAlloc on success, freed below via LocalFree.
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            return Err(StorageError::SecretEncryptFailed);
        }

        let out = unsafe {
            let bytes = if out_blob.cbData == 0 || out_blob.pbData.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
            };
            if !out_blob.pbData.is_null() {
                LocalFree(out_blob.pbData as _);
            }
            bytes
        };
        Ok(out)
    }

    fn open(&self, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, StorageError> {
        use std::ptr;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        if ciphertext.is_empty() {
            return Err(StorageError::SecretDecryptFailed);
        }
        let len = u32::try_from(ciphertext.len()).map_err(|_| StorageError::SecretDecryptFailed)?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: ciphertext.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        // SAFETY: `in_blob` points to valid `ciphertext` slice; output buffer freed via LocalFree.
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            return Err(StorageError::SecretDecryptFailed);
        }

        let out = unsafe {
            let bytes = if out_blob.cbData == 0 || out_blob.pbData.is_null() {
                Zeroizing::new(Vec::new())
            } else {
                let slice =
                    std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
                let z = Zeroizing::new(slice.to_vec());
                std::ptr::write_bytes(out_blob.pbData, 0, out_blob.cbData as usize);
                z
            };
            if !out_blob.pbData.is_null() {
                LocalFree(out_blob.pbData as _);
            }
            bytes
        };
        Ok(out)
    }
}

#[cfg(not(windows))]
impl SecretCipher for DpapiCipher {
    fn seal(&self, _plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
        Err(StorageError::SecretEncryptFailed)
    }

    fn open(&self, _ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, StorageError> {
        Err(StorageError::SecretDecryptFailed)
    }
}

pub struct LocalKeyAeadCipher {
    key: ring::aead::LessSafeKey,
    rng: ring::rand::SystemRandom,
}

pub struct LocalKeyAeadInit {
    pub cipher: LocalKeyAeadCipher,
    pub created_new_key: bool,
    pub quarantined_corrupt_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterKeyStatus {
    pub created_new_key: bool,
    pub quarantined_corrupt_key: bool,
    pub migrated_from_keyfile: bool,
    pub degraded_to_keyfile: bool,
    pub backend_name: String,
}

impl Default for MasterKeyStatus {
    fn default() -> Self {
        Self {
            created_new_key: false,
            quarantined_corrupt_key: false,
            migrated_from_keyfile: false,
            degraded_to_keyfile: false,
            backend_name: secret_storage_backend_name().to_string(),
        }
    }
}

pub const DEGRADED_KEYFILE_BACKEND_NAME: &str =
    "本地密钥文件降级态 (0600 ChaCha20-Poly1305)";

const STALE_KEY_TMP_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60);

pub(crate) fn cleanup_stale_key_tmp_files(key_path: &std::path::Path, max_age: std::time::Duration) {
    let Some(parent) = key_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return;
    };
    let Some(base_name) = key_path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let prefix = format!("{base_name}.tmp.");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(&prefix) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let is_stale = meta
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= max_age);
        if is_stale {
            let _ = std::fs::remove_file(&path);
        }
    }
}

impl LocalKeyAeadCipher {
    pub fn from_key_bytes(key_bytes: &[u8; 32]) -> Result<Self, StorageError> {
        let unbound = ring::aead::UnboundKey::new(&ring::aead::CHACHA20_POLY1305, key_bytes)
            .map_err(|_| StorageError::SecretEncryptFailed)?;
        Ok(Self {
            key: ring::aead::LessSafeKey::new(unbound),
            rng: ring::rand::SystemRandom::new(),
        })
    }

    pub fn ephemeral() -> Result<Self, StorageError> {
        use ring::rand::SecureRandom;
        let rng = ring::rand::SystemRandom::new();
        let mut key_bytes = Zeroizing::new([0u8; 32]);
        rng.fill(key_bytes.as_mut_slice())
            .map_err(|_| StorageError::SecretEncryptFailed)?;
        Self::from_key_bytes(&key_bytes)
    }

    pub fn from_or_create_key_file(key_path: &std::path::Path) -> Result<Self, StorageError> {
        Ok(Self::from_or_create_key_file_with_status(key_path)?.cipher)
    }

    pub fn from_or_create_key_file_with_status(
        key_path: &std::path::Path,
    ) -> Result<LocalKeyAeadInit, StorageError> {
        Self::from_or_create_key_file_with_options_and_status(key_path, true)
    }

    pub(crate) fn from_or_create_key_file_with_options_and_status(
        key_path: &std::path::Path,
        allow_hard_link: bool,
    ) -> Result<LocalKeyAeadInit, StorageError> {
        use ring::rand::SecureRandom;
        use std::io::Write;

        cleanup_stale_key_tmp_files(key_path, STALE_KEY_TMP_MAX_AGE);

        let mut quarantined_corrupt_key = false;
        match std::fs::symlink_metadata(key_path) {
            Ok(_meta) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = _meta.permissions().mode();
                    // Only strip group/other/exec bits; never grant owner r/w on an intentionally locked (e.g. 0o000/0o400) key file.
                    if (mode & 0o177) != 0 {
                        let _ = std::fs::set_permissions(
                            key_path,
                            std::fs::Permissions::from_mode(mode & 0o600),
                        );
                    }
                }
                match std::fs::read(key_path) {
                    Ok(raw_vec) => {
                        let raw = Zeroizing::new(raw_vec);
                        if raw.len() == 32 {
                            let mut arr = Zeroizing::new([0u8; 32]);
                            arr.copy_from_slice(&raw);
                            return Ok(LocalKeyAeadInit {
                                cipher: Self::from_key_bytes(&arr)?,
                                created_new_key: false,
                                quarantined_corrupt_key: false,
                            });
                        }
                        drop(raw);
                        if crate::quarantine_file_with_timestamp(
                            key_path,
                            crate::current_unix_ms(),
                        )
                        .is_none()
                        {
                            return Err(StorageError::Sqlite(
                                "failed to quarantine corrupted master key".into(),
                            ));
                        }
                        quarantined_corrupt_key = true;
                        eprintln!(
                            "[bcm-storage] quarantined corrupted .master.key and regenerating clean key"
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(StorageError::Sqlite(format!(
                            "read existing master key failed: {e}"
                        )));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(StorageError::Sqlite(format!(
                    "stat existing master key failed: {e}"
                )));
            }
        }

        if let Some(parent) = key_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| StorageError::Sqlite(format!("create key dir: {e}")))?;
            }
        }

        let rng = ring::rand::SystemRandom::new();
        let mut key_bytes = Zeroizing::new([0u8; 32]);
        rng.fill(key_bytes.as_mut_slice())
            .map_err(|_| StorageError::SecretEncryptFailed)?;

        let tmp_seq = {
            static KEY_TMP_SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            KEY_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        };
        let tmp_path = crate::sqlite_sidecar_path(
            key_path,
            &format!(".tmp.{}.{tmp_seq}", crate::current_unix_ms()),
        );
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut won_existing_key = false;
        let write_result = (|| -> Result<(), StorageError> {
            let mut file = opts
                .open(&tmp_path)
                .map_err(|_| StorageError::SecretEncryptFailed)?;
            file.write_all(key_bytes.as_slice())
                .and_then(|_| file.sync_all())
                .map_err(|_| StorageError::SecretEncryptFailed)?;
            drop(file);

            if allow_hard_link {
                match std::fs::hard_link(&tmp_path, key_path) {
                    Ok(()) => {
                        let _ = std::fs::remove_file(&tmp_path);
                        return Ok(());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        let _ = std::fs::remove_file(&tmp_path);
                        won_existing_key = true;
                        return Ok(());
                    }
                    Err(_) => {}
                }
            }

            // Filesystem does not support hard_link (or fallback forced): guard rename via
            // OS advisory file lock on `.lock` (never unlinking the lock file) so concurrent
            // initializers serialize cleanly without stale-delete TOCTOU races.
            let lock_path = crate::sqlite_sidecar_path(key_path, ".lock");
            let mut lock_opts = std::fs::OpenOptions::new();
            lock_opts.read(true).write(true).create(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                lock_opts.mode(0o600);
            }
            let lock_file = lock_opts
                .open(&lock_path)
                .map_err(|_| StorageError::SecretEncryptFailed)?;
            let mut lock_acquired = false;
            for attempt in 0..40_u32 {
                match lock_file.try_lock() {
                    Ok(()) => {
                        lock_acquired = true;
                        break;
                    }
                    Err(std::fs::TryLockError::WouldBlock) => {
                        if attempt < 39 {
                            std::thread::sleep(std::time::Duration::from_millis(25));
                        }
                    }
                    Err(_) => break,
                }
            }
            if !lock_acquired {
                return Err(StorageError::SecretEncryptFailed);
            }
            let res = match std::fs::symlink_metadata(key_path) {
                Ok(_) => {
                    let _ = std::fs::remove_file(&tmp_path);
                    won_existing_key = true;
                    Ok(())
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::rename(&tmp_path, key_path)
                        .map_err(|_| StorageError::SecretEncryptFailed)
                }
                Err(_) => Err(StorageError::SecretEncryptFailed),
            };
            drop(lock_file);
            res
        })();
        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }

        if won_existing_key {
            drop(key_bytes);
            let raw_vec = std::fs::read(key_path).map_err(|e| {
                StorageError::Sqlite(format!("read winning master key failed: {e}"))
            })?;
            let raw = Zeroizing::new(raw_vec);
            if raw.len() == 32 {
                let mut arr = Zeroizing::new([0u8; 32]);
                arr.copy_from_slice(&raw);
                return Ok(LocalKeyAeadInit {
                    cipher: Self::from_key_bytes(&arr)?,
                    created_new_key: false,
                    quarantined_corrupt_key,
                });
            }
            return Err(StorageError::SecretDecryptFailed);
        }

        Ok(LocalKeyAeadInit {
            cipher: Self::from_key_bytes(&key_bytes)?,
            created_new_key: true,
            quarantined_corrupt_key,
        })
    }
}

impl SecretCipher for LocalKeyAeadCipher {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
        use ring::aead::{Aad, Nonce, NONCE_LEN};
        use ring::rand::SecureRandom;

        let mut nonce_bytes = [0u8; NONCE_LEN];
        self.rng
            .fill(&mut nonce_bytes)
            .map_err(|_| StorageError::SecretEncryptFailed)?;

        let mut in_out = Zeroizing::new(plaintext.to_vec());
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(b"bcm-v2-secret"),
                &mut *in_out,
            )
            .map_err(|_| StorageError::SecretEncryptFailed)?;

        let mut out = Vec::with_capacity(NONCE_LEN + in_out.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&in_out);
        Ok(out)
    }

    fn open(&self, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, StorageError> {
        use ring::aead::{Aad, Nonce, CHACHA20_POLY1305, NONCE_LEN};

        if ciphertext.len() < NONCE_LEN + CHACHA20_POLY1305.tag_len() {
            return Err(StorageError::SecretDecryptFailed);
        }
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&ciphertext[..NONCE_LEN]);
        let mut in_out = Zeroizing::new(ciphertext[NONCE_LEN..].to_vec());
        let plain = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(b"bcm-v2-secret"),
                &mut in_out,
            )
            .map_err(|_| StorageError::SecretDecryptFailed)?;
        Ok(Zeroizing::new(plain.to_vec()))
    }
}

pub fn platform_cipher_for_db(
    db_path: &std::path::Path,
) -> Result<std::sync::Arc<dyn SecretCipher>, StorageError> {
    Ok(platform_cipher_for_db_with_status(db_path)?.0)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn encode_hex_32(bytes: &[u8; 32]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(64));
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut *out, "{b:02x}");
    }
    out
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn decode_hex_32(raw: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
    let s = std::str::from_utf8(raw).ok()?.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = Zeroizing::new([0u8; 32]);
    let (pairs, _) = s.as_bytes().as_chunks::<2>();
    for (i, pair) in pairs.iter().enumerate() {
        let hex_str = std::str::from_utf8(pair).ok()?;
        out[i] = u8::from_str_radix(hex_str, 16).ok()?;
    }
    Some(out)
}

#[cfg(not(windows))]
pub(crate) fn keyring_account_id(db_path: &std::path::Path) -> String {
    let abs = std::fs::canonicalize(db_path).unwrap_or_else(|_| {
        if let (Some(parent), Some(name)) = (db_path.parent(), db_path.file_name()) {
            let canon_parent =
                std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            canon_parent.join(name)
        } else {
            db_path.to_path_buf()
        }
    });
    let digest = ring::digest::digest(&ring::digest::SHA256, abs.to_string_lossy().as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &digest.as_ref()[..16] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("bcm_v2:{hex}")
}

#[cfg(not(windows))]
fn is_ephemeral_test_db_path(db_path: &std::path::Path) -> bool {
    if std::env::var_os("BCM_DISABLE_OS_KEYRING").is_some_and(|v| v == "1") {
        return true;
    }
    let mut temp_roots: Vec<std::path::PathBuf> = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(std::env::var_os)
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .collect();
    #[cfg(unix)]
    {
        temp_roots.push(std::path::PathBuf::from("/tmp"));
    }
    for root in temp_roots {
        if db_path.starts_with(&root) {
            return true;
        }
        if let Ok(canon_root) = std::fs::canonicalize(&root) {
            if db_path.starts_with(&canon_root) {
                return true;
            }
            if let Some(parent) = db_path.parent() {
                if let Ok(canon_parent) = std::fs::canonicalize(parent) {
                    if canon_parent.starts_with(&canon_root) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(not(windows))]
fn secure_overwrite_and_remove(path: &std::path::Path) {
    use std::io::Write;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        let len = usize::try_from(meta.len()).unwrap_or(32).clamp(32, 4096);
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(path) {
            let zeros = vec![0u8; len];
            let _ = f.write_all(&zeros);
            let _ = f.sync_all();
        }
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(target_os = "android")]
fn write_atomic_sealed_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), StorageError> {
    use std::io::Write;
    cleanup_stale_key_tmp_files(path, STALE_KEY_TMP_MAX_AGE);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| StorageError::Sqlite(format!("create sealed key dir: {e}")))?;
        }
    }
    let tmp_path = crate::sqlite_sidecar_path(
        path,
        &format!(".tmp.{}", crate::current_unix_ms()),
    );
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let res = (|| -> Result<(), StorageError> {
        let mut f = opts
            .open(&tmp_path)
            .map_err(|_| StorageError::SecretEncryptFailed)?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|_| StorageError::SecretEncryptFailed)?;
        drop(f);
        std::fs::rename(&tmp_path, path).map_err(|_| StorageError::SecretEncryptFailed)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    res
}

pub trait AndroidKeystoreBridge: Send + Sync {
    fn wrap_key(&self, alias: &str, plain_key: &[u8; 32]) -> Result<Vec<u8>, String>;
    fn unwrap_key(&self, alias: &str, wrapped_blob: &[u8]) -> Result<Zeroizing<[u8; 32]>, String>;
}

#[cfg(target_os = "android")]
static ANDROID_KEYSTORE_BRIDGE: std::sync::OnceLock<std::sync::Arc<dyn AndroidKeystoreBridge>> =
    std::sync::OnceLock::new();

pub fn register_android_keystore_bridge(bridge: std::sync::Arc<dyn AndroidKeystoreBridge>) {
    #[cfg(target_os = "android")]
    {
        let _ = ANDROID_KEYSTORE_BRIDGE.set(bridge);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = bridge;
    }
}

#[cfg(not(windows))]
pub(crate) trait OsKeyringBackend: Send + Sync {
    fn backend_label(&self) -> &'static str;
    fn load_key(
        &self,
        account_id: &str,
        db_path: &std::path::Path,
    ) -> Result<Option<Zeroizing<[u8; 32]>>, String>;
    fn store_key(
        &self,
        account_id: &str,
        db_path: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<(), String>;
}

#[cfg(target_os = "macos")]
struct MacOsKeychainBackend;

#[cfg(target_os = "macos")]
impl MacOsKeychainBackend {
    const SERVICE: &'static str = "com.bcm.terminal.master-key";
}

#[cfg(target_os = "macos")]
impl OsKeyringBackend for MacOsKeychainBackend {
    fn backend_label(&self) -> &'static str {
        "macOS Keychain (系统凭据库)"
    }

    fn load_key(
        &self,
        account_id: &str,
        _db_path: &std::path::Path,
    ) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        use security_framework::passwords::get_generic_password;
        match get_generic_password(Self::SERVICE, account_id) {
            Ok(raw) => {
                let z = Zeroizing::new(raw);
                if z.len() == 32 {
                    let mut arr = Zeroizing::new([0u8; 32]);
                    arr.copy_from_slice(&z);
                    return Ok(Some(arr));
                }
                decode_hex_32(&z)
                    .map(Some)
                    .ok_or_else(|| "macOS Keychain 中的主密钥格式异常".to_string())
            }
            Err(err) => {
                // errSecItemNotFound == -25300
                if err.code() == -25300 {
                    Ok(None)
                } else {
                    Err(format!("macOS Keychain 读取失败 (code={}): {err}", err.code()))
                }
            }
        }
    }

    fn store_key(
        &self,
        account_id: &str,
        _db_path: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<(), String> {
        use security_framework::passwords::set_generic_password;
        let encoded = encode_hex_32(key);
        set_generic_password(Self::SERVICE, account_id, encoded.as_bytes())
            .map_err(|e| format!("macOS Keychain 写入失败 (code={}): {e}", e.code()))
    }
}

#[cfg(target_os = "linux")]
struct LinuxSecretServiceBackend;

#[cfg(target_os = "linux")]
impl LinuxSecretServiceBackend {
    const SERVICE_ATTR: &'static str = "com.bcm.terminal.master-key";
    const BUS_NAME: &'static str = "org.freedesktop.secrets";
    const SERVICE_PATH: &'static str = "/org/freedesktop/secrets";
    const SERVICE_IFACE: &'static str = "org.freedesktop.Secret.Service";
    const COLLECTION_PATH: &'static str = "/org/freedesktop/secrets/aliases/default";
    const COLLECTION_IFACE: &'static str = "org.freedesktop.Secret.Collection";
    const SESSION_IFACE: &'static str = "org.freedesktop.Secret.Session";

    fn open_plain_session(
        conn: &zbus::blocking::Connection,
    ) -> Result<zbus::zvariant::OwnedObjectPath, String> {
        let reply = conn
            .call_method(
                Some(Self::BUS_NAME),
                Self::SERVICE_PATH,
                Some(Self::SERVICE_IFACE),
                "OpenSession",
                &("plain", zbus::zvariant::Value::from("")),
            )
            .map_err(|e| format!("Secret Service OpenSession failed: {e}"))?;
        let (_out, session): (zbus::zvariant::OwnedValue, zbus::zvariant::OwnedObjectPath) =
            reply
                .body()
                .deserialize()
                .map_err(|e| format!("Secret Service OpenSession decode failed: {e}"))?;
        Ok(session)
    }

    fn close_session(
        conn: &zbus::blocking::Connection,
        session: &zbus::zvariant::OwnedObjectPath,
    ) {
        let _ = conn.call_method(
            Some(Self::BUS_NAME),
            session.as_str(),
            Some(Self::SESSION_IFACE),
            "Close",
            &(),
        );
    }
}

#[cfg(target_os = "linux")]
impl OsKeyringBackend for LinuxSecretServiceBackend {
    fn backend_label(&self) -> &'static str {
        "Linux Secret Service (系统凭据库)"
    }

    fn load_key(
        &self,
        account_id: &str,
        _db_path: &std::path::Path,
    ) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        type SecretStruct = (
            zbus::zvariant::OwnedObjectPath,
            Vec<u8>,
            Vec<u8>,
            String,
        );
        let conn = zbus::blocking::Connection::session()
            .map_err(|e| format!("D-Bus session unavailable: {e}"))?;
        let session = Self::open_plain_session(&conn)?;
        let mut attrs = std::collections::HashMap::new();
        attrs.insert("service", Self::SERVICE_ATTR);
        attrs.insert("account", account_id);
        let search_res = conn.call_method(
            Some(Self::BUS_NAME),
            Self::SERVICE_PATH,
            Some(Self::SERVICE_IFACE),
            "SearchItems",
            &(attrs,),
        );
        let (unlocked, locked): (
            Vec<zbus::zvariant::OwnedObjectPath>,
            Vec<zbus::zvariant::OwnedObjectPath>,
        ) = match search_res.and_then(|m| m.body().deserialize()) {
            Ok(v) => v,
            Err(e) => {
                Self::close_session(&conn, &session);
                return Err(format!("Secret Service SearchItems failed: {e}"));
            }
        };
        let target_item = if let Some(first) = unlocked.into_iter().next() {
            first
        } else if let Some(first_locked) = locked.into_iter().next() {
            let unlock_res = conn
                .call_method(
                    Some(Self::BUS_NAME),
                    Self::SERVICE_PATH,
                    Some(Self::SERVICE_IFACE),
                    "Unlock",
                    &(vec![first_locked],),
                )
                .and_then(|m| m.body().deserialize::<(Vec<zbus::zvariant::OwnedObjectPath>, zbus::zvariant::OwnedObjectPath)>());
            match unlock_res {
                Ok((now_unlocked, prompt)) if prompt.as_str() == "/" => {
                    if let Some(item) = now_unlocked.into_iter().next() {
                        item
                    } else {
                        Self::close_session(&conn, &session);
                        return Err("Secret Service item remains locked".into());
                    }
                }
                _ => {
                    Self::close_session(&conn, &session);
                    return Err("Secret Service collection is locked".into());
                }
            }
        } else {
            Self::close_session(&conn, &session);
            return Ok(None);
        };

        let secrets_res = conn.call_method(
            Some(Self::BUS_NAME),
            Self::SERVICE_PATH,
            Some(Self::SERVICE_IFACE),
            "GetSecrets",
            &(vec![target_item.clone()], session.clone()),
        );
        Self::close_session(&conn, &session);

        let map: std::collections::HashMap<zbus::zvariant::OwnedObjectPath, SecretStruct> =
            secrets_res
                .and_then(|m| m.body().deserialize())
                .map_err(|e| format!("Secret Service GetSecrets failed: {e}"))?;
        let Some((_sess, _params, raw_val, _ct)) = map.get(&target_item) else {
            return Ok(None);
        };
        let z = Zeroizing::new(raw_val.clone());
        decode_hex_32(&z)
            .map(Some)
            .ok_or_else(|| "Linux Secret Service 中的主密钥格式异常".to_string())
    }

    fn store_key(
        &self,
        account_id: &str,
        _db_path: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<(), String> {
        let conn = zbus::blocking::Connection::session()
            .map_err(|e| format!("D-Bus session unavailable: {e}"))?;
        let session = Self::open_plain_session(&conn)?;
        let encoded = encode_hex_32(key);

        let mut attrs = std::collections::HashMap::new();
        attrs.insert("service".to_string(), Self::SERVICE_ATTR.to_string());
        attrs.insert("account".to_string(), account_id.to_string());

        let mut props: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
            std::collections::HashMap::new();
        props.insert(
            "org.freedesktop.Secret.Item.Label",
            zbus::zvariant::Value::from("BCM Terminal Master Key"),
        );
        props.insert(
            "org.freedesktop.Secret.Item.Attributes",
            zbus::zvariant::Value::from(attrs),
        );

        let secret: (zbus::zvariant::ObjectPath<'_>, &[u8], &[u8], &str) = (
            session.as_ref(),
            &[],
            encoded.as_bytes(),
            "text/plain",
        );
        let create_res = conn.call_method(
            Some(Self::BUS_NAME),
            Self::COLLECTION_PATH,
            Some(Self::COLLECTION_IFACE),
            "CreateItem",
            &(props, secret, true),
        );
        Self::close_session(&conn, &session);

        let (item_path, prompt_path): (
            zbus::zvariant::OwnedObjectPath,
            zbus::zvariant::OwnedObjectPath,
        ) = create_res
            .and_then(|m| m.body().deserialize())
            .map_err(|e| format!("Secret Service CreateItem failed: {e}"))?;
        if item_path.as_str() == "/" || prompt_path.as_str() != "/" {
            return Err("Secret Service CreateItem requires interactive unlock".into());
        }
        Ok(())
    }
}

#[cfg(target_os = "android")]
struct AndroidKeystoreFileBackend;

#[cfg(target_os = "android")]
impl OsKeyringBackend for AndroidKeystoreFileBackend {
    fn backend_label(&self) -> &'static str {
        "Android Keystore (硬件 AES-GCM)"
    }

    fn load_key(
        &self,
        account_id: &str,
        db_path: &std::path::Path,
    ) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
        let Some(bridge) = ANDROID_KEYSTORE_BRIDGE.get() else {
            return Err("Android Keystore 桥接尚未就绪".into());
        };
        let sealed_path = db_path.with_extension("master.key.sealed");
        match std::fs::read(&sealed_path) {
            Ok(blob) => {
                let alias = format!("com.bcm.terminal.{account_id}");
                bridge.unwrap_key(&alias, &blob).map(Some)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("读取 Android Keystore 封装密钥失败: {e}")),
        }
    }

    fn store_key(
        &self,
        account_id: &str,
        db_path: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<(), String> {
        let Some(bridge) = ANDROID_KEYSTORE_BRIDGE.get() else {
            return Err("Android Keystore 桥接尚未就绪".into());
        };
        let alias = format!("com.bcm.terminal.{account_id}");
        let blob = bridge.wrap_key(&alias, key)?;
        let verified = bridge.unwrap_key(&alias, &blob)?;
        if verified.as_ref() != key {
            return Err("Android Keystore 密钥回读校验不一致".into());
        }
        let sealed_path = db_path.with_extension("master.key.sealed");
        write_atomic_sealed_file(&sealed_path, &blob)
            .map_err(|e| format!("写入 Android Keystore 封装密钥失败: {e}"))
    }
}

#[cfg(not(windows))]
fn existing_db_has_secrets(db_path: &std::path::Path) -> Result<bool, StorageError> {
    if !db_path.exists() {
        return Ok(false);
    }
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| StorageError::Sqlite(format!("inspect secrets before keyring fallback: {e}")))?;
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'secrets')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| StorageError::Sqlite(format!("inspect secrets table: {e}")))?;
    if !has_table {
        return Ok(false);
    }
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM secrets", [], |r| r.get(0))
        .map_err(|e| StorageError::Sqlite(format!("count secrets: {e}")))?;
    Ok(count > 0)
}

#[cfg(not(windows))]
pub(crate) fn platform_cipher_for_db_with_keyring(
    db_path: &std::path::Path,
    keyring: Option<&dyn OsKeyringBackend>,
) -> Result<(std::sync::Arc<dyn SecretCipher>, MasterKeyStatus), StorageError> {
    let key_path = db_path.with_extension("master.key");
    let sealed_path = db_path.with_extension("master.key.sealed");
    cleanup_stale_key_tmp_files(&key_path, STALE_KEY_TMP_MAX_AGE);
    cleanup_stale_key_tmp_files(&sealed_path, STALE_KEY_TMP_MAX_AGE);
    let Some(backend) = keyring else {
        let init = LocalKeyAeadCipher::from_or_create_key_file_with_status(&key_path)?;
        return Ok((
            std::sync::Arc::new(init.cipher),
            MasterKeyStatus {
                created_new_key: init.created_new_key,
                quarantined_corrupt_key: init.quarantined_corrupt_key,
                migrated_from_keyfile: false,
                degraded_to_keyfile: false,
                backend_name: secret_storage_backend_name().to_string(),
            },
        ));
    };

    let account_id = keyring_account_id(db_path);
    match backend.load_key(&account_id, db_path) {
        Ok(Some(existing_key)) => {
            if let Ok(raw) = std::fs::read(&key_path) {
                let z = Zeroizing::new(raw);
                if z.len() == 32 && z.as_slice() == existing_key.as_slice() {
                    secure_overwrite_and_remove(&key_path);
                }
            }
            return Ok((
                std::sync::Arc::new(LocalKeyAeadCipher::from_key_bytes(&existing_key)?),
                MasterKeyStatus {
                    created_new_key: false,
                    quarantined_corrupt_key: false,
                    migrated_from_keyfile: false,
                    degraded_to_keyfile: false,
                    backend_name: backend.backend_label().to_string(),
                },
            ));
        }
        Ok(None) => {
            let mut quarantined_corrupt_key = false;
            let mut existing_valid_key = false;
            if std::fs::symlink_metadata(&key_path).is_ok() {
                if let Ok(raw_vec) = std::fs::read(&key_path) {
                    let raw = Zeroizing::new(raw_vec);
                    if raw.len() == 32 {
                        existing_valid_key = true;
                        let mut arr = Zeroizing::new([0u8; 32]);
                        arr.copy_from_slice(&raw);
                        if backend.store_key(&account_id, db_path, &arr).is_ok()
                            && backend
                                .load_key(&account_id, db_path)
                                .ok()
                                .flatten()
                                .is_some_and(|v| v.as_slice() == arr.as_slice())
                        {
                            secure_overwrite_and_remove(&key_path);
                            return Ok((
                                std::sync::Arc::new(LocalKeyAeadCipher::from_key_bytes(&arr)?),
                                MasterKeyStatus {
                                    created_new_key: false,
                                    quarantined_corrupt_key: false,
                                    migrated_from_keyfile: true,
                                    degraded_to_keyfile: false,
                                    backend_name: backend.backend_label().to_string(),
                                },
                            ));
                        }
                    } else {
                        if crate::quarantine_file_with_timestamp(
                            &key_path,
                            crate::current_unix_ms(),
                        )
                        .is_none()
                        {
                            return Err(StorageError::Sqlite(
                                "failed to quarantine corrupted master key".into(),
                            ));
                        }
                        quarantined_corrupt_key = true;
                    }
                }
            }

            // Only mint a fresh key in OS keyring if no valid existing `.master.key` is awaiting migration.
            if !existing_valid_key {
                use ring::rand::SecureRandom;
                let rng = ring::rand::SystemRandom::new();
                let mut fresh = Zeroizing::new([0u8; 32]);
                rng.fill(fresh.as_mut_slice())
                    .map_err(|_| StorageError::SecretEncryptFailed)?;
                if backend.store_key(&account_id, db_path, &fresh).is_ok() {
                    if backend
                        .load_key(&account_id, db_path)
                        .ok()
                        .flatten()
                        .is_some_and(|v| v.as_slice() == fresh.as_slice())
                    {
                        return Ok((
                            std::sync::Arc::new(LocalKeyAeadCipher::from_key_bytes(&fresh)?),
                            MasterKeyStatus {
                                created_new_key: true,
                                quarantined_corrupt_key,
                                migrated_from_keyfile: false,
                                degraded_to_keyfile: false,
                                backend_name: backend.backend_label().to_string(),
                            },
                        ));
                    }
                    // `store_key` succeeded (key now exists in OS keyring), so never fall back to
                    // creating a second divergent `.master.key` on disk.
                    return Err(StorageError::SecretEncryptFailed);
                }
            }
        }
        Err(err) => {
            if sealed_path.exists() {
                return Err(StorageError::Sqlite(format!(
                    "硬件封装主密钥文件存在但解封失败，拒绝生成新密钥以防分叉: {err}"
                )));
            }
            if !key_path.exists() && existing_db_has_secrets(db_path).unwrap_or(true) {
                return Err(StorageError::Sqlite(format!(
                    "系统凭据库当前不可用或已锁定，为防止已有加密凭据分叉，已拒绝新建本地密钥文件: {err}"
                )));
            }
            eprintln!("[bcm-storage] OS keyring unavailable ({err}); degrading to local keyfile");
        }
    }

    // Explicit degraded fallback to 0600 keyfile only when no sealed/keyring-backed secrets exist yet
    // or a valid local `.master.key` is already present on disk.
    if !key_path.exists() && (sealed_path.exists() || existing_db_has_secrets(db_path).unwrap_or(true)) {
        return Err(StorageError::SecretDecryptFailed);
    }
    let init = LocalKeyAeadCipher::from_or_create_key_file_with_status(&key_path)?;
    Ok((
        std::sync::Arc::new(init.cipher),
        MasterKeyStatus {
            created_new_key: init.created_new_key,
            quarantined_corrupt_key: init.quarantined_corrupt_key,
            migrated_from_keyfile: false,
            degraded_to_keyfile: true,
            backend_name: DEGRADED_KEYFILE_BACKEND_NAME.to_string(),
        },
    ))
}

pub fn platform_cipher_for_db_with_status(
    db_path: &std::path::Path,
) -> Result<(std::sync::Arc<dyn SecretCipher>, MasterKeyStatus), StorageError> {
    #[cfg(windows)]
    {
        let _ = db_path;
        Ok((
            std::sync::Arc::new(DpapiCipher),
            MasterKeyStatus::default(),
        ))
    }
    #[cfg(not(windows))]
    {
        if is_ephemeral_test_db_path(db_path) {
            return platform_cipher_for_db_with_keyring(db_path, None);
        }
        #[cfg(target_os = "macos")]
        {
            let backend = MacOsKeychainBackend;
            platform_cipher_for_db_with_keyring(db_path, Some(&backend))
        }
        #[cfg(target_os = "linux")]
        {
            let backend = LinuxSecretServiceBackend;
            platform_cipher_for_db_with_keyring(db_path, Some(&backend))
        }
        #[cfg(target_os = "android")]
        {
            let backend = AndroidKeystoreFileBackend;
            platform_cipher_for_db_with_keyring(db_path, Some(&backend))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
        {
            platform_cipher_for_db_with_keyring(db_path, None)
        }
    }
}

pub fn platform_cipher_in_memory() -> Result<std::sync::Arc<dyn SecretCipher>, StorageError> {
    #[cfg(windows)]
    {
        Ok(std::sync::Arc::new(DpapiCipher))
    }
    #[cfg(not(windows))]
    {
        Ok(std::sync::Arc::new(LocalKeyAeadCipher::ephemeral()?))
    }
}

pub fn secret_storage_backend_name() -> &'static str {
    #[cfg(windows)]
    {
        "Windows DPAPI (CryptProtectData)"
    }
    #[cfg(target_os = "macos")]
    {
        "macOS Keychain (系统凭据库)"
    }
    #[cfg(target_os = "linux")]
    {
        "Linux Secret Service (系统凭据库)"
    }
    #[cfg(target_os = "android")]
    {
        "Android Keystore (硬件 AES-GCM)"
    }
    #[cfg(all(
        not(windows),
        not(target_os = "macos"),
        not(target_os = "linux"),
        not(target_os = "android")
    ))]
    {
        "OS 0600 KeyFile (ChaCha20-Poly1305)"
    }
}
