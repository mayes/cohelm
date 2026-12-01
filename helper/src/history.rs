//! What Agents did and how the person answered each Pause, kept on this
//! computer only (ADR 0011).
//!
//! Each entry holds the Agent, what happened, the site by its host and
//! whether it was in a tab or a Background window. No page content, no full
//! addresses and nothing an Agent typed. The person reads it in Cohelm and
//! can clear it. The file sits in the browser profile, beside the Agents the
//! person allowed, and the Helper never sends it anywhere.

use std::{
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use tokio::sync::watch;

/// How many entries Cohelm keeps. Older ones drop off.
pub const MAX_ENTRIES: usize = 1000;
/// How many of the newest entries Cohelm's pages are given.
pub const SHOWN: usize = 200;

/// The history of Agent steps and Pauses.
pub struct History {
    file: Option<PathBuf>,
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

#[derive(Default)]
struct State {
    entries: VecDeque<Value>,
    /// Lines in the file, which grows by appending and is rewritten when it
    /// holds twice what's kept.
    lines: usize,
}

/// Where a step happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Tab,
    Background,
}

impl Place {
    fn name(self) -> &'static str {
        match self {
            Self::Tab => "tab",
            Self::Background => "background",
        }
    }
}

/// How an Agent's step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The tool ran and reported an error.
    Failed,
    /// Cohelm or the person didn't let it run.
    Blocked,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
        }
    }
}

impl History {
    /// The history kept in `file`, or in memory only with None.
    pub fn load(file: Option<PathBuf>) -> Self {
        let mut state = State::default();
        if let Some(text) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                state.lines += 1;
                if let Ok(entry) = serde_json::from_str::<Value>(line)
                    && entry.is_object()
                {
                    state.entries.push_back(entry);
                    if state.entries.len() > MAX_ENTRIES {
                        state.entries.pop_front();
                    }
                }
            }
        }
        Self {
            file,
            state: Mutex::new(state),
            changed: watch::channel(()).0,
        }
    }

    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An Agent's step with `tool`.
    pub fn action(
        &self,
        agent: &str,
        tool: &str,
        site: Option<&str>,
        place: Place,
        outcome: Outcome,
    ) {
        self.add(json!({
            "at": now(),
            "agent": agent,
            "kind": "action",
            "tool": tool,
            "site": site,
            "place": place.name(),
            "outcome": outcome.name(),
        }));
    }

    /// The person's answer to a Pause: `answer` is allowed, blocked, timed
    /// out and the like.
    pub fn pause(&self, agent: &str, says: &str, site: Option<&str>, place: Place, answer: &str) {
        self.add(json!({
            "at": now(),
            "agent": agent,
            "kind": "pause",
            "step": says,
            "site": site,
            "place": place.name(),
            "answer": answer,
        }));
    }

    fn add(&self, entry: Value) {
        let mut state = self.lock();
        state.entries.push_back(entry.clone());
        if state.entries.len() > MAX_ENTRIES {
            state.entries.pop_front();
        }
        state.lines += 1;
        if state.lines > 2 * MAX_ENTRIES {
            self.rewrite(&mut state);
        } else if let Some(file) = &self.file {
            let appended = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(file)
                .and_then(|mut f| writeln!(f, "{entry}"));
            if let Err(e) = appended {
                tracing::warn!("couldn't save the history: {e}");
            }
        }
        drop(state);
        self.changed.send_replace(());
    }

    /// Write the file afresh with what's kept.
    fn rewrite(&self, state: &mut State) {
        state.lines = state.entries.len();
        let Some(file) = &self.file else {
            return;
        };
        let mut text = String::new();
        for entry in &state.entries {
            text.push_str(&entry.to_string());
            text.push('\n');
        }
        if let Err(e) = std::fs::write(file, text) {
            tracing::warn!("couldn't save the history: {e}");
        }
    }

    /// Forget it all, on the person's word.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.entries.clear();
        self.rewrite(&mut state);
        drop(state);
        tracing::info!("the person cleared the history");
        self.changed.send_replace(());
    }

    /// Every entry kept, oldest first.
    pub fn entries(&self) -> Vec<Value> {
        self.lock().entries.iter().cloned().collect()
    }

    /// The newest entries, newest first, as Cohelm's pages show them.
    pub fn to_json(&self) -> Value {
        Value::Array(
            self.lock()
                .entries
                .iter()
                .rev()
                .take(SHOWN)
                .cloned()
                .collect(),
        )
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_pauses_are_kept_across_restarts_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history.jsonl");
        let history = History::load(Some(file.clone()));
        history.action(
            "helper",
            "navigate_page",
            Some("mail.example"),
            Place::Background,
            Outcome::Done,
        );
        history.pause(
            "helper",
            "helper wants to click “Send”.",
            Some("mail.example"),
            Place::Tab,
            "blocked",
        );

        let again = History::load(Some(file.clone()));
        let entries = again.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["tool"], "navigate_page");
        assert_eq!(entries[0]["place"], "background");
        assert_eq!(entries[1]["answer"], "blocked");
        assert_eq!(again.to_json()[0]["kind"], "pause", "newest first");

        again.clear();
        assert!(again.entries().is_empty());
        assert!(History::load(Some(file)).entries().is_empty());
    }

    #[test]
    fn only_the_newest_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history.jsonl");
        let history = History::load(Some(file.clone()));
        for i in 0..(2 * MAX_ENTRIES + 5) {
            history.action(&format!("a{i}"), "click", None, Place::Tab, Outcome::Done);
        }
        let kept = History::load(Some(file.clone())).entries();
        assert_eq!(kept.len(), MAX_ENTRIES);
        assert_eq!(
            kept.last().unwrap()["agent"],
            format!("a{}", 2 * MAX_ENTRIES + 4)
        );
        let lines = std::fs::read_to_string(file).unwrap().lines().count();
        assert!(lines <= 2 * MAX_ENTRIES, "the file stays bounded: {lines}");
        assert_eq!(history.to_json().as_array().unwrap().len(), SHOWN);
    }
}
