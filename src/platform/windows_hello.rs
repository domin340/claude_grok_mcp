use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Security::Credentials::{
    KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus,
};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, IsWindowVisible, SetForegroundWindow,
};
use windows::core::{Array, Error, HSTRING, w};
use zeroize::Zeroizing;

use super::{ApprovalError, Approver, Signature};

/// Name of the Windows Hello credential. Not a secret.
const CREDENTIAL: &str = "grok-mcp";

pub struct WindowsHello;

fn failed(_: Error) -> ApprovalError {
    ApprovalError::Failed
}

fn check(status: KeyCredentialStatus) -> Result<(), ApprovalError> {
    match status {
        KeyCredentialStatus::Success => Ok(()),
        KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => {
            Err(ApprovalError::Refused)
        }
        KeyCredentialStatus::NotFound => Err(ApprovalError::Missing),
        KeyCredentialStatus::SecurityDeviceLocked => Err(ApprovalError::Locked),
        _ => Err(ApprovalError::Failed),
    }
}

/// Windows can open the prompt behind other windows when a desktop program asks,
/// so bring it to the front once.
fn with_prompt_in_front<T>(ask: impl FnOnce() -> T) -> T {
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                // SAFETY: plain window lookups; a stale handle only makes them fail.
                unsafe {
                    if let Ok(window) = FindWindowW(w!("Credential Dialog Xaml Host"), None)
                        && IsWindowVisible(window).as_bool()
                    {
                        if GetForegroundWindow() == window {
                            return;
                        }
                        let _ = SetForegroundWindow(window);
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let result = ask();
        done.store(true, Ordering::Relaxed);
        result
    })
}

impl Approver for WindowsHello {
    fn is_set_up(&self) -> bool {
        KeyCredentialManager::IsSupportedAsync().and_then(|op| op.join()).unwrap_or(false)
    }

    fn create(&self) -> Result<(), ApprovalError> {
        with_prompt_in_front(|| {
            let made = KeyCredentialManager::RequestCreateAsync(
                &HSTRING::from(CREDENTIAL),
                KeyCredentialCreationOption::ReplaceExisting,
            )
            .and_then(|op| op.join())
            .map_err(failed)?;
            check(made.Status().map_err(failed)?)
        })
    }

    fn sign(&self, challenge: &[u8]) -> Result<Signature, ApprovalError> {
        with_prompt_in_front(|| {
            let opened = KeyCredentialManager::OpenAsync(&HSTRING::from(CREDENTIAL))
                .and_then(|op| op.join())
                .map_err(failed)?;
            check(opened.Status().map_err(failed)?)?;
            let data = CryptographicBuffer::CreateFromByteArray(challenge).map_err(failed)?;
            let signed = opened
                .Credential()
                .and_then(|c| c.RequestSignAsync(&data))
                .and_then(|op| op.join())
                .map_err(failed)?;
            check(signed.Status().map_err(failed)?)?;
            let buffer = signed.Result().map_err(failed)?;
            let mut bytes = Array::<u8>::new();
            CryptographicBuffer::CopyToByteArray(&buffer, &mut bytes).map_err(failed)?;
            Ok(Zeroizing::new(bytes.to_vec()))
        })
    }

    fn delete(&self) -> Result<(), ApprovalError> {
        KeyCredentialManager::DeleteAsync(&HSTRING::from(CREDENTIAL))
            .and_then(|op| op.join())
            .map_err(failed)
    }
}
