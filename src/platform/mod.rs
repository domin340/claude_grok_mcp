//! The parts that differ between systems: asking the person to approve a signature, and to
//! allow another model. A macOS version would add files here, using the Keychain with Touch ID.

use std::time::Duration;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Answer {
    Yes,
    No,
    /// The time ran out, or the app stopped waiting.
    Nobody,
    /// This system can't show the question.
    Unavailable,
}

/// Asks the person outside Claude's app, for apps that can't show a question from a server.
pub trait Asker: Send + Sync {
    /// Blocks until an answer, `wait` has passed or `give_up` says so.
    fn ask(&self, text: &str, wait: Duration, give_up: &(dyn Fn() -> bool + Sync)) -> Answer;
}

#[cfg(windows)]
mod windows_ask;
#[cfg(windows)]
pub use windows_ask::WindowsAsker as SystemAsker;

#[cfg(windows)]
mod windows_hello;
#[cfg(windows)]
pub use windows_hello::WindowsHello as SystemApprover;

#[cfg(not(windows))]
pub struct SystemAsker;

#[cfg(not(windows))]
impl Asker for SystemAsker {
    fn ask(&self, _: &str, _: Duration, _: &(dyn Fn() -> bool + Sync)) -> Answer {
        Answer::Unavailable
    }
}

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
