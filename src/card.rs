//! The question about another model as a card in the chat, for apps that show MCP Apps.
//!
//! Claude Desktop starts this program twice: Claude's own calls reach one copy, and clicks in
//! cards reach the other. The two share small files. Apps should hide the card's tools from
//! Claude, but this doesn't rely on that: the copy that serves Claude never takes an answer.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::vault::random;

pub const ADDRESS: &str = "ui://grok-mcp/model-question";
pub const MIME: &str = "text/html;profile=mcp-app";
pub const HTML: &str = include_str!("card.html");
/// A question nobody answers is dropped after this long.
pub const OPEN_TIME: Duration = Duration::from_secs(600);

/// What the card shows. All text comes from here, not from Claude's call.
#[derive(Clone, Serialize, Deserialize)]
pub struct Shown {
    pub model: String,
    pub preferred: String,
    pub price: String,
    pub search: String,
}

#[derive(Serialize, Deserialize)]
struct Question {
    shown: Shown,
    /// The app and the copy of this program that Claude's call came through.
    app: String,
    copy: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Allowed,
    Denied,
    /// No click in time. The card can still be answered.
    NotYet,
    /// The card opened, but its clicks reach the same copy as Claude's calls.
    CantTell,
    /// The app gave up on the call.
    Nobody,
}

pub struct Cards {
    folder: PathBuf,
    /// Tells the copies of this program apart.
    copy: String,
    serves_claude: AtomicBool,
    /// One-time IDs handed to cards, by request. Never written to disk or shown to Claude.
    ids: Mutex<HashMap<String, String>>,
}

pub fn hex<const N: usize>() -> Result<String, String> {
    let bytes = random::<N>().map_err(|e| e.message().to_owned())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn is_request(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Cards {
    pub fn new(data_folder: &Path) -> Self {
        Self {
            folder: data_folder.join("questions"),
            copy: hex::<16>().unwrap_or_default(),
            serves_claude: AtomicBool::new(false),
            ids: Mutex::default(),
        }
    }

    /// From now on, this copy takes no answers.
    pub fn claude_called(&self) {
        self.serves_claude.store(true, Ordering::SeqCst);
    }

    fn file(&self, request: &str, kind: &str) -> PathBuf {
        self.folder.join(format!("{request}.{kind}"))
    }

    fn mark(&self, request: &str, kind: &str, text: &str) -> bool {
        // Only the first one counts.
        std::fs::File::create_new(self.file(request, kind)).and_then(|mut f| f.write_all(text.as_bytes())).is_ok()
    }

    fn has(&self, request: &str, kind: &str) -> bool {
        self.file(request, kind).exists()
    }

    fn age(path: &Path) -> Option<Duration> {
        let written = path.metadata().ok()?.modified().ok()?;
        Some(SystemTime::now().duration_since(written).unwrap_or_default())
    }

    /// Opens a question and returns its number.
    pub fn open(&self, shown: Shown, app: &str) -> Result<String, String> {
        let failed = |_| "The question for the person could not be saved, so nothing was sent.".to_owned();
        std::fs::create_dir_all(&self.folder).map_err(failed)?;
        for old in std::fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            if Self::age(&old.path()).is_some_and(|age| age > OPEN_TIME * 2) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let request = hex::<8>()?;
        let question = Question { shown, app: app.to_owned(), copy: self.copy.clone() };
        let text = serde_json::to_vec(&question).unwrap_or_default();
        crate::files::replace(&self.file(&request, "json"), &text).map_err(failed)?;
        Ok(request)
    }

    pub fn close(&self, request: &str) {
        // The question goes first, so no answer can arrive in between.
        for kind in ["json", "seen", "same", "late", "answer"] {
            let _ = std::fs::remove_file(self.file(request, kind));
        }
    }

    pub fn answer(&self, request: &str) -> Option<bool> {
        match std::fs::read_to_string(self.file(request, "answer")).ok()?.as_str() {
            "allow" => Some(true),
            // Empty for a moment while it is being written.
            "" => None,
            _ => Some(false),
        }
    }

    /// The card opened where its clicks can't be told from Claude's calls.
    pub fn cant_tell(&self, request: &str) -> bool {
        self.has(request, "same")
    }

    /// Waits for the click. `opening` is how long the card may take to appear.
    pub fn wait(&self, request: &str, opening: Duration, wait: Duration, give_up: &dyn Fn() -> bool) -> Reply {
        let _ = std::fs::remove_file(self.file(request, "late"));
        let start = Instant::now();
        let mut ending = false;
        loop {
            if give_up() {
                return Reply::Nobody;
            }
            match self.answer(request) {
                Some(true) => return Reply::Allowed,
                Some(false) => return Reply::Denied,
                None => {}
            }
            if self.cant_tell(request) {
                return Reply::CantTell;
            }
            if ending {
                return Reply::NotYet;
            }
            if start.elapsed() > if self.has(request, "seen") { wait } else { opening } {
                // One more look after this, so a click in this moment isn't lost.
                self.mark(request, "late", "");
                ending = true;
                continue;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn read(&self, request: &str) -> Option<Question> {
        let path = self.file(request, "json");
        let fresh = Self::age(&path)? < OPEN_TIME;
        fresh.then(|| serde_json::from_slice(&std::fs::read(path).ok()?).ok()).flatten()
    }

    /// Whether answers through this connection can't come from Claude.
    fn may_answer(&self, question: &Question, app: &str) -> bool {
        !self.serves_claude.load(Ordering::SeqCst)
            && !app.is_empty()
            && !self.copy.is_empty()
            && question.app != app
            && question.copy != self.copy
    }

    /// For the card: the newest open question.
    pub fn question(&self, app: &str) -> Value {
        let mut open: Vec<_> = std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| {
                let request = f.file_name().to_str()?.strip_suffix(".json")?.to_owned();
                let age = Self::age(&f.path())?;
                (is_request(&request) && !self.has(&request, "answer")).then_some((age, request))
            })
            .collect();
        open.sort();
        for (_, request) in open {
            let Some(question) = self.read(&request) else { continue };
            if !self.may_answer(&question, app) {
                self.mark(&request, "same", "");
                return json!({ "state": "elsewhere" });
            }
            let Ok(id) = hex::<16>() else { break };
            self.mark(&request, "seen", "");
            self.ids.lock().unwrap_or_else(PoisonError::into_inner).insert(request.clone(), id.clone());
            return json!({ "state": "open", "request": request, "id": id, "shown": question.shown });
        }
        json!({ "state": "none" })
    }

    /// For the card: records the person's click.
    pub fn decide(&self, app: &str, args: &Value) -> Value {
        let text = |name: &str| args.get(name).and_then(Value::as_str).unwrap_or("");
        let (request, decision) = (text("request"), text("decision"));
        let closed = json!({ "state": "closed" });
        if !is_request(request) || !["allow", "deny"].contains(&decision) {
            return closed;
        }
        let Some(question) = self.read(request) else { return closed };
        if !self.may_answer(&question, app) {
            return json!({ "state": "elsewhere" });
        }
        let mut ids = self.ids.lock().unwrap_or_else(PoisonError::into_inner);
        if ids.get(request).is_none_or(|id| id != text("id")) {
            return closed;
        }
        ids.remove(request);
        if !self.mark(request, "answer", decision) {
            return closed;
        }
        // Whether Claude has stopped waiting, so the person has to tell it to go on.
        json!({ "state": decision, "ended": self.has(request, "late") })
    }
}
