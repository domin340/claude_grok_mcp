//! The encrypted key file, and the unlocked key while it is in use.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::platform::{ApprovalError, Approver};
use crate::secret::Key;

const PURPOSE: &[u8] = b"grok-mcp key v1";

/// Nothing here opens the key without a newly approved signature.
#[derive(Clone, Serialize, Deserialize)]
struct Sealed {
    version: u32,
    challenge: Vec<u8>,
    salt: Vec<u8>,
    nonce: Vec<u8>,
    data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    NoKey,
    Approval(ApprovalError),
    CannotOpen,
    CannotSave,
    Internal,
}

impl VaultError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoKey => {
                "No API key is saved. The person needs to run `grok-mcp set-key` in their own terminal. Never ask for the key in a chat."
            }
            Self::Approval(e) => e.message(),
            Self::CannotOpen => {
                "The saved key could not be opened. The person needs to run set-key again."
            }
            Self::CannotSave => "The key file could not be written.",
            Self::Internal => "Encryption failed.",
        }
    }
}

pub fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| VaultError::Internal)?;
    Ok(out)
}

fn cipher(signature: &[u8], salt: &[u8]) -> Result<Aes256Gcm, VaultError> {
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(salt), signature)
        .expand(PURPOSE, key.as_mut())
        .map_err(|_| VaultError::Internal)?;
    Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| VaultError::Internal)
}

fn seal(key: &Key, signature: &[u8], challenge: &[u8]) -> Result<Sealed, VaultError> {
    let (salt, nonce) = (random::<32>()?, random::<12>()?);
    let data = cipher(signature, &salt)?
        .encrypt(&Nonce::from(nonce), Payload { msg: key.expose().as_bytes(), aad: PURPOSE })
        .map_err(|_| VaultError::Internal)?;
    Ok(Sealed { version: 1, challenge: challenge.to_vec(), salt: salt.to_vec(), nonce: nonce.to_vec(), data })
}

fn open(sealed: &Sealed, signature: &[u8]) -> Result<Key, VaultError> {
    let nonce: [u8; 12] =
        sealed.nonce.as_slice().try_into().map_err(|_| VaultError::CannotOpen)?;
    let plain = cipher(signature, &sealed.salt)?
        .decrypt(&Nonce::from(nonce), Payload { msg: &sealed.data, aad: PURPOSE })
        .map(Zeroizing::new)
        .map_err(|_| VaultError::CannotOpen)?;
    std::str::from_utf8(&plain).ok().and_then(Key::parse).ok_or(VaultError::CannotOpen)
}

struct Loaded {
    key: Arc<Key>,
    used: Instant,
}

pub struct Vault {
    approver: Box<dyn Approver>,
    file: PathBuf,
    idle: Duration,
    loaded: Mutex<Option<Loaded>>,
    refused_at: Mutex<Option<Instant>>,
}

fn grab<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Vault {
    pub fn new(approver: Box<dyn Approver>, folder: &Path, idle: Duration) -> Self {
        Self {
            approver,
            file: folder.join("key.json"),
            idle,
            loaded: Mutex::default(),
            refused_at: Mutex::default(),
        }
    }

    pub fn is_set_up(&self) -> bool {
        self.approver.is_set_up()
    }

    pub fn is_saved(&self) -> bool {
        self.file.exists()
    }

    pub fn is_loaded(&self) -> bool {
        grab(&self.loaded).as_ref().is_some_and(|l| l.used.elapsed() < self.idle)
    }

    /// Encrypts and saves a new key. Asks for approval twice: to create the credential and to use it.
    pub fn save(&self, key: &Key) -> Result<(), VaultError> {
        if !self.approver.is_set_up() {
            return Err(VaultError::Approval(ApprovalError::NotSetUp));
        }
        self.approver.create().map_err(VaultError::Approval)?;
        let challenge = random::<32>()?;
        let signature = self.approver.sign(&challenge).map_err(VaultError::Approval)?;
        let text = serde_json::to_vec(&seal(key, &signature, &challenge)?)
            .map_err(|_| VaultError::Internal)?;
        crate::files::replace(&self.file, &text).map_err(|_| VaultError::CannotSave)?;
        self.wipe();
        Ok(())
    }

    pub fn delete(&self) -> Result<(), VaultError> {
        self.wipe();
        match std::fs::remove_file(&self.file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(VaultError::CannotSave),
            _ => {}
        }
        match self.approver.delete() {
            Ok(()) | Err(ApprovalError::Missing) => Ok(()),
            Err(e) => Err(VaultError::Approval(e)),
        }
    }

    /// The unlocked key, asking the person first if it isn't loaded.
    pub fn unlock(&self) -> Result<Arc<Key>, VaultError> {
        let asked = Instant::now();
        // Held while the prompt is open, so requests made together share one prompt.
        let mut slot = grab(&self.loaded);
        if let Some(loaded) = slot.as_mut() {
            if loaded.used.elapsed() < self.idle {
                loaded.used = Instant::now();
                return Ok(loaded.key.clone());
            }
            *slot = None;
        }
        // A refusal also answers every request that was already waiting for that prompt.
        if grab(&self.refused_at).is_some_and(|at| at >= asked) {
            return Err(VaultError::Approval(ApprovalError::Refused));
        }
        let text = std::fs::read(&self.file).map_err(|_| VaultError::NoKey)?;
        let sealed: Sealed = serde_json::from_slice(&text).map_err(|_| VaultError::CannotOpen)?;
        let signature = self.approver.sign(&sealed.challenge).map_err(|e| {
            if e == ApprovalError::Refused {
                *grab(&self.refused_at) = Some(Instant::now());
            }
            VaultError::Approval(e)
        })?;
        let key = Arc::new(open(&sealed, &signature)?);
        *slot = Some(Loaded { key: key.clone(), used: Instant::now() });
        Ok(key)
    }

    /// Wipes the key once it has been idle for long enough. Never waits for an open prompt.
    pub fn wipe_if_idle(&self) {
        if let Ok(mut slot) = self.loaded.try_lock()
            && slot.as_ref().is_some_and(|l| l.used.elapsed() >= self.idle)
        {
            *slot = None;
        }
    }

    pub fn wipe(&self) {
        *grab(&self.loaded) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeApprover, KEY, folder};
    use std::sync::atomic::Ordering;

    fn vault(name: &str, idle: Duration) -> (FakeApprover, Vault, PathBuf) {
        let approver = FakeApprover::default();
        let dir = folder(name);
        (approver.clone(), Vault::new(Box::new(approver), &dir, idle), dir)
    }

    const LONG: Duration = Duration::from_secs(900);

    #[test]
    fn saves_and_unlocks_with_one_prompt() {
        let (approver, vault, dir) = vault("vault", LONG);
        assert_eq!(vault.unlock().err(), Some(VaultError::NoKey));
        vault.save(&Key::parse(KEY).unwrap()).unwrap();
        let before = approver.prompts.load(Ordering::SeqCst);
        assert!(!vault.is_loaded());
        assert!(vault.unlock().unwrap().expose() == KEY);
        assert!(vault.unlock().is_ok() && vault.is_loaded());
        assert_eq!(approver.prompts.load(Ordering::SeqCst) - before, 1);
        let disk = std::fs::read_to_string(dir.join("key.json")).unwrap();
        let sealed: Sealed = serde_json::from_str(&disk).unwrap();
        assert!(!Key::parse(KEY).unwrap().appears_in(&disk));
        assert!(!sealed.data.windows(8).any(|w| KEY.as_bytes().windows(8).any(|k| k == w)));
    }

    #[test]
    fn idle_key_is_wiped_and_asks_again() {
        let (approver, vault, _) = vault("idle", Duration::from_millis(30));
        vault.save(&Key::parse(KEY).unwrap()).unwrap();
        vault.unlock().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        assert!(!vault.is_loaded());
        vault.wipe_if_idle();
        assert!(grab(&vault.loaded).is_none());
        let before = approver.prompts.load(Ordering::SeqCst);
        vault.unlock().unwrap();
        assert_eq!(approver.prompts.load(Ordering::SeqCst) - before, 1);
    }

    #[test]
    fn requests_made_together_share_one_prompt() {
        for refuse in [false, true] {
            let (approver, vault, _) = vault(if refuse { "burst-no" } else { "burst-yes" }, LONG);
            vault.save(&Key::parse(KEY).unwrap()).unwrap();
            approver.refuse.store(refuse, Ordering::SeqCst);
            approver.slow.store(true, Ordering::SeqCst);
            let before = approver.prompts.load(Ordering::SeqCst);
            std::thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| assert_eq!(vault.unlock().is_err(), refuse));
                }
            });
            assert_eq!(approver.prompts.load(Ordering::SeqCst) - before, 1);
            // A later request may ask again.
            assert_eq!(vault.unlock().is_err(), refuse);
        }
    }

    #[test]
    fn a_reset_credential_or_changed_file_does_not_open() {
        let (approver, vault, dir) = vault("reset", LONG);
        vault.save(&Key::parse(KEY).unwrap()).unwrap();
        approver.create().unwrap();
        assert_eq!(vault.unlock().err(), Some(VaultError::CannotOpen));
        std::fs::write(dir.join("key.json"), "{}").unwrap();
        assert_eq!(vault.unlock().err(), Some(VaultError::CannotOpen));
        vault.delete().unwrap();
        assert!(!vault.is_saved());
    }
}
