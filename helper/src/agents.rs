//! Which Agents may drive the person's browser.
//!
//! An MCP client is known by the name it gives itself. The first time a
//! client the person hasn't approved calls a tool, the call is held until the
//! person allows or declines it in Cohelm. Allowed names are kept in a file
//! beside the profile, so they survive a restart; declined ones are refused
//! until Cohelm restarts, so a client that retries doesn't ask again and
//! again. Disconnecting an Agent forgets its approval and ends its sessions.
//!
//! A client's name is its own claim. Approval keeps out clients the person
//! didn't set up; it can't keep out a program on this computer that poses as
//! one, which could read the browser profile anyway (ADR 0007).

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

use crate::background::AgentMode;

/// An MCP session, as the Helper's HTTP server names it.
pub type SessionId = Arc<str>;

/// The longest name kept for an Agent; longer ones are cut.
const MAX_NAME: usize = 64;
/// A client that doesn't keep a session counts as connected for this long
/// after its last call.
const RECENT: Duration = Duration::from_secs(5 * 60);

/// Why an Agent's call was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The person declined it.
    Declined(String),
    /// The person hasn't answered yet.
    Waiting(String),
    /// Nothing in Cohelm can ask the person: the built-in extension isn't
    /// loaded.
    CantAsk(String),
    /// The client gave no name, so the person couldn't tell it apart.
    Unnamed,
    /// The client's name is longer than the person could read.
    LongName,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Declined(name) => write!(
                f,
                "The person declined to let {name} use their browser. \
                 They can allow it from Cohelm's Agents list."
            ),
            Self::Waiting(name) => write!(
                f,
                "Cohelm is asking the person whether {name} may use their browser. \
                 Ask them to answer in Cohelm, then try again."
            ),
            Self::CantAsk(name) => write!(
                f,
                "Cohelm can't ask the person about {name}: its built-in extension isn't \
                 loaded. Start Cohelm with it (COHELM_EXTENSION_DIR when run from source)."
            ),
            Self::Unnamed => write!(
                f,
                "Cohelm lets in only MCP clients that give their name (clientInfo.name)."
            ),
            Self::LongName => write!(
                f,
                "Cohelm lets in only MCP clients whose name is at most {MAX_NAME} characters."
            ),
        }
    }
}

/// Who may drive the browser, who is asking and who is connected.
pub struct Agents {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    file: Option<PathBuf>,
}

#[derive(Default)]
struct State {
    allowed: BTreeSet<String>,
    declined: BTreeSet<String>,
    /// Agents waiting on the person, with the calls held for each.
    asking: BTreeMap<String, Vec<oneshot::Sender<bool>>>,
    /// Agents that have called a tool since they were allowed.
    seen: BTreeMap<String, Seen>,
    /// Where each Agent works, for those the person picked for.
    modes: BTreeMap<String, AgentMode>,
    /// Local plugins the person approved, running now, by the name each
    /// uses Cohelm's tools as. They need no other approval.
    trusted: BTreeSet<String>,
}

struct Seen {
    sessions: HashSet<SessionId>,
    last: Instant,
}

/// What the person sees: a copy of the lists, newest state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub asking: Vec<String>,
    pub connected: Vec<String>,
    pub allowed: Vec<String>,
    pub declined: Vec<String>,
    /// The Agents the person picked a place to work for.
    pub modes: BTreeMap<String, AgentMode>,
}

impl Snapshot {
    pub fn to_json(&self) -> Value {
        json!({
            "asking": self.asking,
            "connected": self.connected,
            "allowed": self.allowed,
            "declined": self.declined,
            "modes": self
                .modes
                .iter()
                .map(|(name, mode)| (name.clone(), json!(mode.name())))
                .collect::<serde_json::Map<_, _>>(),
        })
    }
}

impl Agents {
    /// Load the allowed Agents from `file`, if given. A missing or unreadable
    /// file means no Agent is allowed yet.
    pub(crate) fn load(file: Option<PathBuf>) -> Arc<Self> {
        let saved = file
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let modes = saved
            .as_ref()
            .and_then(|saved| saved["modes"].as_object())
            .into_iter()
            .flatten()
            .filter_map(|(name, mode)| Some((name_of(name).ok()?, mode.as_str()?.parse().ok()?)))
            .collect();
        let allowed = saved
            .map(|saved| {
                saved["allowed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter_map(|n| name_of(n).ok())
                    .collect()
            })
            .unwrap_or_default();
        Arc::new(Self {
            state: Mutex::new(State {
                allowed,
                modes,
                ..State::default()
            }),
            changed: watch::channel(0).0,
            file,
        })
    }

    /// Let a call from `name` through once the person has allowed it,
    /// waiting up to `wait` for them to answer. With no `wait`, nothing can
    /// ask the person, so only Agents allowed before get in.
    pub(crate) async fn admit(
        &self,
        name: &str,
        session: Option<SessionId>,
        wait: Option<Duration>,
    ) -> Result<(), Refusal> {
        let name = name_of(name)?;
        let answered = {
            let mut state = self.lock();
            if state.allowed.contains(&name) || state.trusted.contains(&name) {
                let fresh = saw(&mut state, name, session);
                drop(state);
                if fresh {
                    self.bump();
                }
                return Ok(());
            }
            if state.declined.contains(&name) {
                return Err(Refusal::Declined(name));
            }
            let Some(wait) = wait else {
                return Err(Refusal::CantAsk(name));
            };
            let (answer, answered) = oneshot::channel();
            let waiting = state.asking.entry(name.clone()).or_default();
            let new = waiting.is_empty();
            waiting.push(answer);
            drop(state);
            if new {
                tracing::info!("{name} asks to use the browser");
                self.bump();
            }
            (answered, wait)
        };
        match tokio::time::timeout(answered.1, answered.0).await {
            Ok(Ok(true)) => {
                let mut state = self.lock();
                // Disconnected again since: the next call asks again.
                if !state.allowed.contains(&name) {
                    return Err(Refusal::Waiting(name));
                }
                let fresh = saw(&mut state, name, session);
                drop(state);
                if fresh {
                    self.bump();
                }
                Ok(())
            }
            Ok(Ok(false)) => Err(Refusal::Declined(name)),
            // Still waiting: keep asking, without this call.
            Ok(Err(_)) | Err(_) => {
                if let Some(waiting) = self.lock().asking.get_mut(&name) {
                    waiting.retain(|a| !a.is_closed());
                }
                Err(Refusal::Waiting(name))
            }
        }
    }

    /// Whether `name` is allowed right now, without asking the person.
    pub(crate) fn is_allowed(&self, name: &str) -> bool {
        name_of(name).is_ok_and(|name| {
            let state = self.lock();
            state.allowed.contains(&name) || state.trusted.contains(&name)
        })
    }

    /// The running plugins, by the names they use Cohelm's tools as. Returns
    /// the sessions of those no longer running, to be ended.
    pub(crate) fn set_trusted(&self, names: BTreeSet<String>) -> Vec<SessionId> {
        let mut state = self.lock();
        if state.trusted == names {
            return Vec::new();
        }
        let gone: Vec<String> = state.trusted.difference(&names).cloned().collect();
        state.trusted = names;
        let sessions = gone
            .iter()
            .filter_map(|name| state.seen.remove(name))
            .flat_map(|seen| seen.sessions)
            .collect();
        drop(state);
        self.bump();
        sessions
    }

    /// The person's answer for `name`. Allowing is remembered across
    /// restarts; declining lasts until Cohelm restarts.
    pub fn answer(&self, name: &str, allow: bool) {
        let Ok(name) = name_of(name) else {
            return;
        };
        let mut state = self.lock();
        if allow {
            state.declined.remove(&name);
            state.allowed.insert(name.clone());
        } else {
            state.allowed.remove(&name);
            state.declined.insert(name.clone());
            state.seen.remove(&name);
        }
        let waiting = state.asking.remove(&name).unwrap_or_default();
        drop(state);
        tracing::info!(
            "the person {} {name}",
            if allow { "allowed" } else { "declined" }
        );
        for answer in waiting {
            let _ = answer.send(allow);
        }
        self.save();
        self.bump();
    }

    /// Where the person wants `name` to work, if they picked.
    pub fn mode_picked(&self, name: &str) -> Option<AgentMode> {
        let name = name_of(name).ok()?;
        self.lock().modes.get(&name).copied()
    }

    /// The person's pick of where `name` works, remembered across restarts.
    pub fn pick_mode(&self, name: &str, mode: AgentMode) {
        let Ok(name) = name_of(name) else {
            return;
        };
        if self.lock().modes.insert(name.clone(), mode) == Some(mode) {
            return;
        }
        tracing::info!("the person set {name} to work {}", mode.name());
        self.save();
        self.bump();
    }

    /// Forget `name`'s approval and return its sessions, to be ended. Its
    /// next call asks the person again.
    pub fn disconnect(&self, name: &str) -> Vec<SessionId> {
        let Ok(name) = name_of(name) else {
            return Vec::new();
        };
        let mut state = self.lock();
        state.allowed.remove(&name);
        let sessions = state
            .seen
            .remove(&name)
            .map(|s| s.sessions.into_iter().collect())
            .unwrap_or_default();
        drop(state);
        tracing::info!("the person disconnected {name}");
        self.save();
        self.bump();
        sessions
    }

    /// Drop sessions that have ended, and clients without a session that
    /// haven't called for a while. An Agent whose last session ended has
    /// finished, so it goes at once.
    pub(crate) fn prune(&self, live: impl Fn(&SessionId) -> bool) {
        let mut changed = false;
        let mut state = self.lock();
        state.seen.retain(|_, seen| {
            let before = seen.sessions.len();
            seen.sessions.retain(|s| live(s));
            changed |= seen.sessions.len() != before;
            let keep = if before > 0 {
                !seen.sessions.is_empty()
            } else {
                seen.last.elapsed() < RECENT
            };
            changed |= !keep;
            keep
        });
        drop(state);
        if changed {
            self.bump();
        }
    }

    /// Every session of every Agent, to check which are still live.
    pub(crate) fn sessions(&self) -> Vec<SessionId> {
        self.lock()
            .seen
            .values()
            .flat_map(|s| s.sessions.iter().cloned())
            .collect()
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = self.lock();
        Snapshot {
            asking: state.asking.keys().cloned().collect(),
            connected: state.seen.keys().cloned().collect(),
            allowed: state.allowed.iter().cloned().collect(),
            declined: state.declined.iter().cloned().collect(),
            modes: state.modes.clone(),
        }
    }

    /// Changes whenever the lists do.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Write the allowed names and the places picked for them, through a
    /// new file so a crash never leaves half of one.
    fn save(&self) {
        let Some(path) = &self.file else {
            return;
        };
        let text = {
            let state = self.lock();
            json!({
                "allowed": state.allowed,
                "modes": state
                    .modes
                    .iter()
                    .map(|(name, mode)| (name.clone(), json!(mode.name())))
                    .collect::<serde_json::Map<_, _>>(),
            })
            .to_string()
        };
        let written = path
            .parent()
            .ok_or_else(|| std::io::Error::other("no folder"))
            .and_then(|dir| {
                std::fs::create_dir_all(dir)?;
                let mut file = tempfile::NamedTempFile::new_in(dir)?;
                std::io::Write::write_all(&mut file, text.as_bytes())?;
                file.persist(path).map_err(|e| e.error)?;
                Ok(())
            });
        if let Err(e) = written {
            tracing::warn!(
                "couldn't save the allowed Agents to {}: {e}",
                path.display()
            );
        }
    }
}

/// Count a call from an allowed Agent, under the same lock as the check
/// that it is allowed. True if it's newly connected.
fn saw(state: &mut State, name: String, session: Option<SessionId>) -> bool {
    let mut fresh = false;
    let seen = state.seen.entry(name).or_insert_with(|| {
        fresh = true;
        Seen {
            sessions: HashSet::new(),
            last: Instant::now(),
        }
    });
    seen.last = Instant::now();
    if let Some(session) = session {
        fresh |= seen.sessions.insert(session);
    }
    fresh
}

/// The name the person sees and approves: the client's own, without control
/// characters or spaces at either end. Each client is told apart by it, so
/// one with no name, or one too long to read, isn't let in.
pub(crate) fn name_of(given: &str) -> Result<String, Refusal> {
    let name: String = given.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim();
    if name.is_empty() {
        Err(Refusal::Unnamed)
    } else if name.chars().count() > MAX_NAME {
        Err(Refusal::LongName)
    } else {
        Ok(name.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(50);

    #[tokio::test]
    async fn a_new_agent_waits_for_the_person_and_is_let_in_once_allowed() {
        let agents = Agents::load(None);
        let held = tokio::spawn({
            let agents = agents.clone();
            async move {
                agents
                    .admit(
                        "claude-code",
                        Some("s1".into()),
                        Some(Duration::from_secs(5)),
                    )
                    .await
            }
        });
        let mut watch = agents.watch();
        while agents.snapshot().asking.is_empty() {
            watch.changed().await.unwrap();
        }
        assert_eq!(agents.snapshot().asking, ["claude-code"]);
        agents.answer("claude-code", true);
        assert_eq!(held.await.unwrap(), Ok(()));
        let now = agents.snapshot();
        assert!(now.asking.is_empty());
        assert_eq!(now.connected, ["claude-code"]);
        assert_eq!(now.allowed, ["claude-code"]);
    }

    #[tokio::test]
    async fn a_declined_agent_is_refused_without_asking_again() {
        let agents = Agents::load(None);
        agents.answer("stranger", false);
        assert_eq!(
            agents.admit("stranger", None, Some(SHORT)).await,
            Err(Refusal::Declined("stranger".into()))
        );
        assert!(agents.snapshot().asking.is_empty());
    }

    #[tokio::test]
    async fn with_nothing_to_ask_only_agents_allowed_before_get_in() {
        let agents = Agents::load(None);
        agents.answer("known", true);
        assert_eq!(agents.admit("known", None, None).await, Ok(()));
        assert_eq!(
            agents.admit("new", None, None).await,
            Err(Refusal::CantAsk("new".into()))
        );
        assert!(agents.snapshot().asking.is_empty());
        assert_eq!(agents.admit("", None, None).await, Err(Refusal::Unnamed));
    }

    #[tokio::test]
    async fn an_unanswered_agent_is_told_to_wait_and_still_asks() {
        let agents = Agents::load(None);
        assert_eq!(
            agents.admit("slow", None, Some(SHORT)).await,
            Err(Refusal::Waiting("slow".into()))
        );
        assert_eq!(agents.snapshot().asking, ["slow"]);
    }

    #[tokio::test]
    async fn approvals_survive_a_restart_and_disconnecting_forgets_them() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Agents.json");
        let agents = Agents::load(Some(file.clone()));
        agents.answer("claude-code", true);
        agents
            .admit("claude-code", Some("s1".into()), Some(SHORT))
            .await
            .unwrap();

        let restarted = Agents::load(Some(file.clone()));
        assert_eq!(
            restarted.admit("claude-code", None, Some(SHORT)).await,
            Ok(()),
            "an allowed Agent isn't asked again"
        );

        let ended = agents.disconnect("claude-code");
        assert_eq!(ended, [SessionId::from("s1")]);
        assert!(agents.snapshot().connected.is_empty());
        let restarted = Agents::load(Some(file));
        assert_eq!(
            restarted.admit("claude-code", None, Some(SHORT)).await,
            Err(Refusal::Waiting("claude-code".into())),
            "a disconnected Agent asks again"
        );
    }

    #[tokio::test]
    async fn ended_sessions_drop_off_the_connected_list() {
        let agents = Agents::load(None);
        agents.answer("a", true);
        agents
            .admit("a", Some("s1".into()), Some(SHORT))
            .await
            .unwrap();
        agents.prune(|_| true);
        assert_eq!(agents.snapshot().connected, ["a"]);
        // Its session ended, so it finished, though it called just now.
        agents.prune(|_| false);
        assert!(agents.snapshot().connected.is_empty());
    }

    #[tokio::test]
    async fn clients_without_a_session_drop_off_after_a_while() {
        let agents = Agents::load(None);
        agents.answer("a", true);
        agents.admit("a", None, Some(SHORT)).await.unwrap();
        agents.prune(|_| false);
        // No session to end, but it called just now.
        assert_eq!(agents.snapshot().connected, ["a"]);
        let mut state = agents.lock();
        let seen = state.seen.get_mut("a").unwrap();
        seen.last = Instant::now().checked_sub(RECENT).unwrap_or(seen.last);
        let long_ago = seen.last.elapsed() >= RECENT;
        drop(state);
        if !long_ago {
            return; // The clock hasn't run long enough to go back that far.
        }
        agents.prune(|_| false);
        assert!(agents.snapshot().connected.is_empty());
    }

    #[test]
    fn names_are_cleaned_up_for_the_person() {
        assert_eq!(name_of("  claude-code \n"), Ok("claude-code".into()));
        assert_eq!(name_of("a\u{7}b"), Ok("ab".into()));
        assert_eq!(name_of(" \n"), Err(Refusal::Unnamed));
        assert_eq!(
            name_of(&"x".repeat(MAX_NAME)).map(|n| n.len()),
            Ok(MAX_NAME)
        );
        assert_eq!(name_of(&"x".repeat(MAX_NAME + 1)), Err(Refusal::LongName));
    }
}
