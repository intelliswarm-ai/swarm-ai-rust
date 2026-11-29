//! Runtime notes drained into the next user turn.
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, Mutex},
    time::SystemTime,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warn,
}
#[derive(Clone, Debug)]
pub struct Reminder {
    pub id: String,
    pub source: String,
    pub message: String,
    pub severity: Severity,
    pub posted_at: SystemTime,
}
type Listener = Arc<dyn Fn(&Reminder) + Send + Sync>;
#[derive(Default)]
struct State {
    pending: Vec<Reminder>,
    once: HashSet<(String, String)>,
    listeners: BTreeMap<u64, Listener>,
    next_listener: u64,
}
#[derive(Default)]
pub struct ReminderChannel {
    state: Mutex<State>,
}
impl ReminderChannel {
    pub fn add_listener(&self, listener: impl Fn(&Reminder) + Send + Sync + 'static) -> u64 {
        let mut state = self.state.lock().unwrap();
        let id = state.next_listener;
        state.next_listener += 1;
        state.listeners.insert(id, Arc::new(listener));
        id
    }
    pub fn remove_listener(&self, id: u64) -> bool {
        self.state.lock().unwrap().listeners.remove(&id).is_some()
    }
    pub fn post(&self, source: &str, message: &str, severity: Severity) -> Result<(), String> {
        self.enqueue(source, message, severity, false).map(|_| ())
    }
    pub fn post_once(
        &self,
        source: &str,
        message: &str,
        severity: Severity,
    ) -> Result<bool, String> {
        self.enqueue(source, message, severity, true)
    }
    fn enqueue(
        &self,
        source: &str,
        message: &str,
        severity: Severity,
        once: bool,
    ) -> Result<bool, String> {
        if source.trim().is_empty() || message.trim().is_empty() {
            return Err("reminder source and message are required".into());
        }
        let reminder = Reminder {
            id: format!("{:032x}", rand::random::<u128>()),
            source: source.into(),
            message: message.into(),
            severity,
            posted_at: SystemTime::now(),
        };
        let listeners: Vec<_> = {
            let mut state = self.state.lock().unwrap();
            if once && !state.once.insert((source.into(), message.into())) {
                return Ok(false);
            }
            state.pending.push(reminder.clone());
            state.listeners.values().cloned().collect()
        };
        for listener in listeners {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(&reminder)));
        }
        Ok(true)
    }
    pub fn peek(&self) -> Vec<Reminder> {
        self.state.lock().unwrap().pending.clone()
    }
    pub fn pending_count(&self) -> usize {
        self.state.lock().unwrap().pending.len()
    }
    pub fn drain(&self) -> Vec<Reminder> {
        std::mem::take(&mut self.state.lock().unwrap().pending)
    }
    pub fn prepend(&self, user: &str) -> String {
        let block = render(&self.drain());
        if block.is_empty() {
            user.into()
        } else {
            format!("{block}\n\n{user}")
        }
    }
}
pub fn render(notes: &[Reminder]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = String::from("<system-reminder>\n");
    for note in notes {
        let tag = if note.severity == Severity::Warn {
            " WARN"
        } else {
            ""
        };
        out.push_str(&format!("[{}{tag}] {}\n", note.source, note.message));
    }
    out.push_str("</system-reminder>");
    out
}
pub fn render_each(notes: &[Reminder]) -> String {
    notes
        .iter()
        .map(|note| render(std::slice::from_ref(note)))
        .collect::<Vec<_>>()
        .join("\n\n")
}
