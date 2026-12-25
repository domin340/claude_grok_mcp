use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, IDCANCEL, IDOK, MB_DEFBUTTON2, MB_ICONQUESTION, MB_OKCANCEL,
    MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW, PostMessageW, SetDlgItemTextW, SetForegroundWindow, WM_CLOSE,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::{Answer, Asker};

const TITLE: PCWSTR = w!("Grok: use another model?");
/// The window class of every Windows message box.
const MESSAGE_BOX: PCWSTR = w!("#32770");

pub struct WindowsAsker;

/// This program's own question. Another program's window with the same title is left alone.
fn our_window() -> Option<HWND> {
    let mut last = None;
    loop {
        // SAFETY: plain window lookups; a stale handle only makes them fail.
        unsafe {
            let window = FindWindowExW(None, last, MESSAGE_BOX, TITLE).ok()?;
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process == std::process::id() {
                return Some(window);
            }
            last = Some(window);
        }
    }
}

fn ask(text: &str, wait: Duration, give_up: &(dyn Fn() -> bool + Sync)) -> Answer {
    let (done, closed) = (AtomicBool::new(false), AtomicBool::new(false));
    let end = Instant::now() + wait;
    let pressed = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut shown = false;
            while !done.load(Ordering::SeqCst) {
                if let Some(window) = our_window() {
                    // SAFETY: the handle is ours; if the window has just closed, the calls only fail.
                    unsafe {
                        if !shown {
                            shown = true;
                            let _ = SetDlgItemTextW(window, IDOK.0, w!("Allow once"));
                            let _ = SetDlgItemTextW(window, IDCANCEL.0, w!("Don't allow"));
                            let _ = SetForegroundWindow(window);
                        }
                        if Instant::now() >= end || give_up() {
                            closed.store(true, Ordering::SeqCst);
                            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        // "Don't allow" has the focus, and these buttons have no letter shortcuts, so typing
        // that lands here by accident can't approve anything.
        let style = MB_OKCANCEL | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_TOPMOST | MB_SETFOREGROUND;
        // SAFETY: both texts outlive the call.
        let pressed = unsafe { MessageBoxW(None, &HSTRING::from(text), TITLE, style) };
        done.store(true, Ordering::SeqCst);
        pressed
    });
    match pressed {
        IDOK => Answer::Yes,
        IDCANCEL if closed.load(Ordering::SeqCst) => Answer::Nobody,
        IDCANCEL => Answer::No,
        _ => Answer::Unavailable,
    }
}

impl Asker for WindowsAsker {
    fn ask(&self, text: &str, wait: Duration, give_up: &(dyn Fn() -> bool + Sync)) -> Answer {
        ask(text, wait, give_up)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, GetDlgItemTextW, WM_CHAR, WM_COMMAND, WM_KEYDOWN};

    /// Opens the real window and does `act` to it from another thread, as the person would.
    fn with_window(wait: Duration, act: impl Fn(HWND) + Send) -> Answer {
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for _ in 0..100 {
                    std::thread::sleep(Duration::from_millis(50));
                    if let Some(window) = our_window() {
                        std::thread::sleep(Duration::from_millis(300));
                        return act(window);
                    }
                }
            });
            ask("This is a test of grok-mcp. It closes by itself.", wait, &|| false)
        })
    }

    fn post(window: HWND, message: u32, value: usize) {
        unsafe { PostMessageW(Some(window), message, WPARAM(value), LPARAM(0)).unwrap() };
    }

    #[test]
    #[ignore = "opens real windows for a few seconds; run with: cargo test real_window -- --ignored"]
    fn the_real_window_allows_only_on_a_clear_yes() {
        let long = Duration::from_secs(20);
        assert_eq!(
            with_window(long, |w| {
                for (button, label) in [(IDOK, "Allow once"), (IDCANCEL, "Don't allow")] {
                    let mut text = [0u16; 32];
                    let n = unsafe { GetDlgItemTextW(w, button.0, &mut text) } as usize;
                    assert_eq!(String::from_utf16_lossy(&text[..n]), label);
                }
                post(w, WM_COMMAND, IDOK.0 as usize);
            }),
            Answer::Yes
        );
        assert_eq!(with_window(long, |w| post(w, WM_COMMAND, IDCANCEL.0 as usize)), Answer::No);
        // The X in the corner.
        assert_eq!(with_window(long, |w| post(w, WM_CLOSE, 0)), Answer::No);
        // Enter, on the button that has the focus.
        assert_eq!(
            with_window(long, |w| post(unsafe { GetDlgItem(Some(w), IDCANCEL.0) }.unwrap(), WM_KEYDOWN, 13)),
            Answer::No
        );
        // Letters do nothing, and then the time runs out.
        let typing = |w| "yoaYOA".bytes().for_each(|b| post(w, WM_CHAR, b.into()));
        assert_eq!(with_window(Duration::from_secs(2), typing), Answer::Nobody);
        // The app cancels the call.
        let start = Instant::now();
        let give_up = || start.elapsed() > Duration::from_secs(1);
        assert_eq!(ask("This is a test of grok-mcp. It closes by itself.", long, &give_up), Answer::Nobody);
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
