//! Credential storage. Passwords never touch `config.toml`.
//!
//! Two backends behind one trait:
//! * [`KeyringStore`]: the OS keyring (Secret Service / Keychain / Credential Manager).
//! * [`VaultStore`]: an encrypted file, used when no keyring is available.
//!   Argon2id derives a 256-bit key from a master password; the whole secret map is
//!   sealed with XChaCha20-Poly1305 (24-byte random nonce, fresh on every write).

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroizing;

pub const SERVICE: &str = "lacznik";

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("the vault is locked: a master password is required")]
    Locked,
    #[error("wrong master password, or the vault file was modified")]
    BadPassword,
    #[error("keyring error: {0}")]
    Keyring(String),
    #[error("vault file error: {0}")]
    Vault(String),
}

pub trait SecretStore: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn set(&self, id: &str, secret: &str) -> Result<(), SecretError>;
    fn get(&self, id: &str) -> Result<Option<String>, SecretError>;
    fn delete(&self, id: &str) -> Result<(), SecretError>;
}

// ---------------------------------------------------------------- keyring

pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    pub fn new(service: &str) -> Self {
        KeyringStore { service: service.to_string() }
    }

    /// Is a keyring actually usable here? Probes with a throw-away entry that is
    /// created and removed again (never touches entries it did not create).
    pub fn probe(service: &str) -> bool {
        let Ok(e) = keyring::Entry::new(service, "__lacznik_probe__") else {
            return false;
        };
        let ok = e.set_password("probe").is_ok() && e.get_password().is_ok();
        let _ = e.delete_credential();
        ok
    }

    fn entry(&self, id: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(&self.service, id).map_err(|e| SecretError::Keyring(e.to_string()))
    }
}

impl SecretStore for KeyringStore {
    fn backend_name(&self) -> &'static str {
        "keyring"
    }

    fn set(&self, id: &str, secret: &str) -> Result<(), SecretError> {
        self.entry(id)?.set_password(secret).map_err(|e| SecretError::Keyring(e.to_string()))
    }

    fn get(&self, id: &str) -> Result<Option<String>, SecretError> {
        match self.entry(id)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Keyring(e.to_string())),
        }
    }

    fn delete(&self, id: &str) -> Result<(), SecretError> {
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Keyring(e.to_string())),
        }
    }
}

// ------------------------------------------------------------------ vault

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    /// OWASP-recommended Argon2id minimum: 19 MiB, 2 passes, 1 lane.
    fn default() -> Self {
        KdfParams { m_cost: 19 * 1024, t_cost: 2, p_cost: 1 }
    }
}

/// On-disk format of the vault (all binary fields base64).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultFile {
    pub version: u8,
    pub kdf: String,
    pub cipher: String,
    pub params: KdfParams,
    pub salt: String,
    pub nonce: String,
    pub ciphertext: String,
}

const VAULT_VERSION: u8 = 1;
const AAD: &[u8] = b"lacznik-vault-v1";

fn derive_key(password: &str, salt: &[u8], p: KdfParams) -> Result<Zeroizing<[u8; 32]>, SecretError> {
    let params = Params::new(p.m_cost, p.t_cost, p.p_cost, Some(32)).map_err(|e| SecretError::Vault(e.to_string()))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|e| SecretError::Vault(e.to_string()))?;
    Ok(key)
}

fn seal(key: &[u8; 32], salt: &[u8], params: KdfParams, map: &BTreeMap<String, String>) -> Result<VaultFile, SecretError> {
    let plain = Zeroizing::new(serde_json::to_vec(map).map_err(|e| SecretError::Vault(e.to_string()))?);
    let mut nonce_bytes = [0u8; 24];
    rand::fill(&mut nonce_bytes[..]);
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|e| SecretError::Vault(e.to_string()))?;
    let nonce = XNonce::try_from(&nonce_bytes[..]).map_err(|_| SecretError::Vault("bad nonce".into()))?;
    let ct = cipher
        .encrypt(&nonce, Payload { msg: &plain, aad: AAD })
        .map_err(|_| SecretError::Vault("encryption failed".into()))?;
    Ok(VaultFile {
        version: VAULT_VERSION,
        kdf: "argon2id".into(),
        cipher: "xchacha20poly1305".into(),
        params,
        salt: B64.encode(salt),
        nonce: B64.encode(nonce_bytes),
        ciphertext: B64.encode(ct),
    })
}

fn open_with_key(key: &[u8; 32], f: &VaultFile) -> Result<BTreeMap<String, String>, SecretError> {
    let nonce_bytes = B64.decode(&f.nonce).map_err(|e| SecretError::Vault(e.to_string()))?;
    let ct = B64.decode(&f.ciphertext).map_err(|e| SecretError::Vault(e.to_string()))?;
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|e| SecretError::Vault(e.to_string()))?;
    let nonce = XNonce::try_from(&nonce_bytes[..]).map_err(|_| SecretError::Vault("bad nonce length".into()))?;
    let plain = Zeroizing::new(cipher.decrypt(&nonce, Payload { msg: &ct, aad: AAD }).map_err(|_| SecretError::BadPassword)?);
    serde_json::from_slice(&plain).map_err(|e| SecretError::Vault(e.to_string()))
}

/// Encrypt a secret map under a master password (pure function, used by tests).
pub fn encrypt_map(password: &str, map: &BTreeMap<String, String>, params: KdfParams) -> Result<VaultFile, SecretError> {
    let mut salt = [0u8; 16];
    rand::fill(&mut salt[..]);
    let key = derive_key(password, &salt, params)?;
    seal(&key, &salt, params, map)
}

/// Decrypt a vault file. Fails with [`SecretError::BadPassword`] on a wrong password or tampering.
pub fn decrypt_map(password: &str, f: &VaultFile) -> Result<BTreeMap<String, String>, SecretError> {
    if f.version != VAULT_VERSION {
        return Err(SecretError::Vault(format!("unsupported vault version {}", f.version)));
    }
    let salt = B64.decode(&f.salt).map_err(|e| SecretError::Vault(e.to_string()))?;
    let key = derive_key(password, &salt, f.params)?;
    open_with_key(&key, f)
}

struct Unlocked {
    key: Zeroizing<[u8; 32]>,
    salt: Vec<u8>,
    params: KdfParams,
    map: BTreeMap<String, String>,
}

pub struct VaultStore {
    path: PathBuf,
    params: KdfParams,
    state: Mutex<Option<Unlocked>>,
}

impl VaultStore {
    pub fn new(path: &Path) -> Self {
        Self::with_params(path, KdfParams::default())
    }

    pub fn with_params(path: &Path, params: KdfParams) -> Self {
        VaultStore { path: path.to_path_buf(), params, state: Mutex::new(None) }
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    pub fn is_unlocked(&self) -> bool {
        self.state.lock().unwrap().is_some()
    }

    /// Unlock the vault, creating it with this master password if it does not exist yet.
    pub fn unlock(&self, master: &str) -> Result<(), SecretError> {
        let unlocked = if self.path.exists() {
            let text = std::fs::read_to_string(&self.path).map_err(|e| SecretError::Vault(e.to_string()))?;
            let f: VaultFile = serde_json::from_str(&text).map_err(|e| SecretError::Vault(e.to_string()))?;
            let salt = B64.decode(&f.salt).map_err(|e| SecretError::Vault(e.to_string()))?;
            let key = derive_key(master, &salt, f.params)?;
            let map = open_with_key(&key, &f)?;
            Unlocked { key, salt, params: f.params, map }
        } else {
            let mut salt = vec![0u8; 16];
            rand::fill(&mut salt[..]);
            let key = derive_key(master, &salt, self.params)?;
            let u = Unlocked { key, salt, params: self.params, map: BTreeMap::new() };
            self.persist(&u)?;
            u
        };
        *self.state.lock().unwrap() = Some(unlocked);
        Ok(())
    }

    pub fn lock(&self) {
        *self.state.lock().unwrap() = None;
    }

    fn persist(&self, u: &Unlocked) -> Result<(), SecretError> {
        let f = seal(&u.key, &u.salt, u.params, &u.map)?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| SecretError::Vault(e.to_string()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&f).map_err(|e| SecretError::Vault(e.to_string()))?)
            .map_err(|e| SecretError::Vault(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| SecretError::Vault(e.to_string()))
    }
}

impl SecretStore for VaultStore {
    fn backend_name(&self) -> &'static str {
        "vault"
    }

    fn set(&self, id: &str, secret: &str) -> Result<(), SecretError> {
        let mut g = self.state.lock().unwrap();
        let u = g.as_mut().ok_or(SecretError::Locked)?;
        u.map.insert(id.to_string(), secret.to_string());
        self.persist(u)
    }

    fn get(&self, id: &str) -> Result<Option<String>, SecretError> {
        let g = self.state.lock().unwrap();
        let u = g.as_ref().ok_or(SecretError::Locked)?;
        Ok(u.map.get(id).cloned())
    }

    fn delete(&self, id: &str) -> Result<(), SecretError> {
        let mut g = self.state.lock().unwrap();
        let u = g.as_mut().ok_or(SecretError::Locked)?;
        if u.map.remove(id).is_some() {
            self.persist(u)?;
        }
        Ok(())
    }
}

/// The store in use: the OS keyring when available, otherwise the encrypted vault.
pub struct Store {
    pub inner: std::sync::Arc<dyn SecretStore>,
    /// Present when the vault backend is active (it may need unlocking).
    pub vault: Option<std::sync::Arc<VaultStore>>,
}

impl Store {
    /// `LACZNIK_SECRETS=vault|keyring` forces a backend; default is auto-detect.
    pub fn open(paths: &crate::config::Paths) -> Store {
        let forced = std::env::var("LACZNIK_SECRETS").unwrap_or_default();
        let use_keyring = match forced.as_str() {
            "vault" => false,
            "keyring" => true,
            _ => KeyringStore::probe(SERVICE),
        };
        if use_keyring {
            Store { inner: std::sync::Arc::new(KeyringStore::new(SERVICE)), vault: None }
        } else {
            let v = std::sync::Arc::new(VaultStore::new(&paths.vault_file()));
            Store { inner: v.clone(), vault: Some(v) }
        }
    }

    pub fn needs_unlock(&self) -> bool {
        self.vault.as_ref().is_some_and(|v| !v.is_unlocked())
    }

    pub fn backend_name(&self) -> &'static str {
        self.inner.backend_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cheap parameters keep the test suite fast; production defaults are covered by `default_params_are_owasp`.
    fn fast() -> KdfParams {
        KdfParams { m_cost: 64, t_cost: 1, p_cost: 1 }
    }

    fn sample() -> BTreeMap<String, String> {
        BTreeMap::from([("a".into(), "pa$$ w0rd żółć".into()), ("b".into(), "".into())])
    }

    #[test]
    fn encryption_round_trip() {
        let f = encrypt_map("master", &sample(), fast()).unwrap();
        assert_eq!(decrypt_map("master", &f).unwrap(), sample());
        // Ciphertext must not leak the plaintext.
        assert!(!f.ciphertext.contains("pa$$"));
        let raw = serde_json::to_string(&f).unwrap();
        assert!(!raw.contains("w0rd"));
    }

    #[test]
    fn wrong_password_and_tampering_fail() {
        let f = encrypt_map("master", &sample(), fast()).unwrap();
        assert!(matches!(decrypt_map("nope", &f), Err(SecretError::BadPassword)));

        let mut ct = B64.decode(&f.ciphertext).unwrap();
        ct[0] ^= 1;
        let tampered = VaultFile { ciphertext: B64.encode(ct), ..f.clone() };
        assert!(matches!(decrypt_map("master", &tampered), Err(SecretError::BadPassword)));
    }

    #[test]
    fn nonce_is_fresh_each_time() {
        let a = encrypt_map("m", &sample(), fast()).unwrap();
        let b = encrypt_map("m", &sample(), fast()).unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.salt, b.salt);
        assert_ne!(a.ciphertext, b.ciphertext);
    }

    #[test]
    fn default_params_are_owasp() {
        let p = KdfParams::default();
        assert!(p.m_cost >= 19 * 1024 && p.t_cost >= 2);
    }

    #[test]
    fn vault_store_persists_across_instances() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.json");
        let v = VaultStore::with_params(&path, fast());
        assert!(matches!(v.get("x"), Err(SecretError::Locked)));
        v.unlock("master").unwrap();
        v.set("x", "secret-1").unwrap();
        v.set("y", "secret-2").unwrap();
        v.delete("y").unwrap();

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(!on_disk.contains("secret-1"));

        let v2 = VaultStore::with_params(&path, fast());
        assert!(matches!(v2.unlock("wrong"), Err(SecretError::BadPassword)));
        v2.unlock("master").unwrap();
        assert_eq!(v2.get("x").unwrap().as_deref(), Some("secret-1"));
        assert_eq!(v2.get("y").unwrap(), None);
    }

    /// Talks to the real OS keyring using a dedicated service name and cleans up.
    /// Skipped silently when no keyring is available (CI, headless).
    #[test]
    fn keyring_round_trip_if_available() {
        let service = "lacznik-test";
        if !KeyringStore::probe(service) {
            eprintln!("no keyring available, skipping");
            return;
        }
        let k = KeyringStore::new(service);
        let id = format!("test-{}", uuid::Uuid::new_v4());
        assert_eq!(k.get(&id).unwrap(), None);
        k.set(&id, "hunter2").unwrap();
        assert_eq!(k.get(&id).unwrap().as_deref(), Some("hunter2"));
        k.delete(&id).unwrap();
        assert_eq!(k.get(&id).unwrap(), None);
    }
}
