//! The one part that differs between systems: asking the person to approve a signature.
//! A macOS version would add a file here that uses the Keychain with Touch ID.

use zeroize::Zeroizing;

pub type Signature = Zeroizing<Vec<u8>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum ApprovalError {
    NotSetUp,
    Refused,
    /// The credential is gone, for example because Windows Hello was reset.
    Missing,
    Locked,
    Failed,
}

impl ApprovalError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotSetUp => {
                "Windows Hello is not set up. Add a PIN under Settings > Accounts > Sign-in options."
            }
            Self::Refused => "The Windows Hello approval was refused, so nothing was sent.",
            Self::Missing => {
                "The saved key can't be opened any more, probably because Windows Hello was reset. The person needs to run set-key again."
            }
            Self::Locked => "The PC's security chip is temporarily locked. Try again later.",
            Self::Failed => "Windows Hello failed.",
        }
    }
}

/// Signs a value only after the person approves. The same value must always give the same signature.
pub trait Approver: Send + Sync {
    fn is_set_up(&self) -> bool;
    /// Creates the credential, replacing an older one.
    fn create(&self) -> Result<(), ApprovalError>;
    fn sign(&self, challenge: &[u8]) -> Result<Signature, ApprovalError>;
    fn delete(&self) -> Result<(), ApprovalError>;
}

#[cfg(windows)]
mod windows_hello;
#[cfg(windows)]
pub use windows_hello::WindowsHello as SystemApprover;

#[cfg(not(windows))]
pub struct SystemApprover;

#[cfg(not(windows))]
impl Approver for SystemApprover {
    fn is_set_up(&self) -> bool {
        false
    }
    fn create(&self) -> Result<(), ApprovalError> {
        Err(ApprovalError::NotSetUp)
    }
    fn sign(&self, _: &[u8]) -> Result<Signature, ApprovalError> {
        Err(ApprovalError::NotSetUp)
    }
    fn delete(&self) -> Result<(), ApprovalError> {
        Ok(())
    }
}
