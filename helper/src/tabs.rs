//! Which of the person's tabs Agents may work in, and the person taking one
//! over and handing it back (ADR 0009).
//!
//! The browser shows every tab to Chrome DevTools MCP as a "tab" target,
//! which it attaches to before it sees the page inside. The bridge asks
//! [`Tabs::admit`] about each one: a tab Agents may not use is let go before
//! Chrome DevTools MCP hears of it, so no Agent can read or act in it. Taking
//! a tab over lets go of it the same way; handing it back attaches Chrome
//! DevTools MCP to it again, as it now stands.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::sync::watch;

use crate::{agents::SessionId, bridge::Asker};

/// Which tabs Agents may attach to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabPolicy {
    /// Only tabs the person shares, the tabs Agents open themselves, and
    /// what those open.
    #[default]
    Chosen,
    /// Every tab, except those the person stops sharing.
    All,
}

impl std::str::FromStr for TabPolicy {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "chosen" => Ok(Self::Chosen),
            "all" => Ok(Self::All),
            other => Err(format!("{other:?} isn't a tab setting; use chosen or all")),
        }
    }
}

/// What the person does about one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAct {
    /// Let Agents work in it.
    Share,
    /// Keep it to themselves from now on.
    Unshare,
    /// Stop Agents in it for now.
    TakeOver,
    /// Let Agents carry on in it.
    HandBack,
}

impl TabAct {
    /// The act as Cohelm's pages name it.
    pub(crate) fn named(name: &str) -> Option<Self> {
        match name {
            "share" => Some(Self::Share),
            "unshare" => Some(Self::Unshare),
            "takeOver" => Some(Self::TakeOver),
            "handBack" => Some(Self::HandBack),
            _ => None,
        }
    }
}

/// How one tab stands with Agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabState {
    /// Agents can't see it.
    Private,
    /// Agents may work in it.
    Shared,
    /// The person has taken it over; Agents wait until they hand it back.
    TakenOver,
}

impl TabState {
    fn name(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Shared => "shared",
            Self::TakenOver => "takenOver",
        }
    }
}

/// Notes kept for Agents that haven't called a tool since.
const MAX_NOTES: usize = 64;
/// MCP sessions whose place in the notes is kept.
const MAX_SESSIONS: usize = 1024;
/// How long the Helper waits to see which page is in a tab.
const LOOK_INSIDE: Duration = Duration::from_secs(2);

/// How long a new tab an Agent asked for may take to appear before Cohelm
/// stops expecting it, so the person's next new tab isn't taken for it.
const OPENING: Duration = Duration::from_secs(10);

/// Whether a tab's address is the one an Agent asked for, give or take the
/// slash a browser adds after a bare host.
fn same_address(url: &str, wanted: &str) -> bool {
    url.trim_end_matches('/') == wanted.trim_end_matches('/')
}

/// The person's tabs as Agents may use them. Shared by the bridge, Cohelm's
/// pages and the MCP server.
pub(crate) struct Tabs {
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

#[derive(Default)]
struct State {
    policy: TabPolicy,
    /// Tabs the person shared, Agents opened, or Agents' pages opened.
    shared: HashSet<String>,
    /// Tabs the person stopped sharing while every tab is shared.
    unshared: HashSet<String>,
    /// Tabs the person has taken over.
    taken: HashSet<String>,
    /// The tab each page Cohelm has seen is in.
    pages: HashMap<String, String>,
    /// Tabs Chrome DevTools MCP is attached to now.
    working: HashSet<String>,
    /// Each open tab's title and address, as the browser reports them.
    known: HashMap<String, (String, String)>,
    /// New tabs Agents asked for whose tab hasn't attached yet: when, and
    /// the address asked for.
    due: VecDeque<(u64, Instant, String)>,
    notes: VecDeque<(u64, String)>,
    last_note: u64,
    /// The last note each Agent session has been given, and when it last
    /// called, counted in calls.
    seen: HashMap<SessionId, (u64, u64)>,
    calls: u64,
}

impl State {
    fn allowed(&self, tab: &str) -> bool {
        !self.taken.contains(tab)
            && match self.policy {
                TabPolicy::Chosen => self.shared.contains(tab),
                TabPolicy::All => !self.unshared.contains(tab),
            }
    }

    fn state(&self, tab: &str) -> TabState {
        if self.taken.contains(tab) {
            TabState::TakenOver
        } else if self.allowed(tab) {
            TabState::Shared
        } else {
            TabState::Private
        }
    }

    fn title(&self, tab: &str) -> String {
        self.known
            .get(tab)
            .map(|(title, _)| title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "untitled".into())
    }

    fn note(&mut self, text: String) {
        self.last_note += 1;
        self.notes.push_back((self.last_note, text));
        while self.notes.len() > MAX_NOTES {
            self.notes.pop_front();
        }
    }
}

impl Tabs {
    pub fn new(policy: TabPolicy) -> Self {
        Self {
            state: Mutex::new(State {
                policy,
                ..State::default()
            }),
            changed: watch::Sender::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn changed(&self) {
        self.changed.send_replace(());
    }

    /// Tells of every change Cohelm's pages show.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Whether Agents may work in this tab now.
    pub fn allowed(&self, tab: &str) -> bool {
        self.lock().allowed(tab)
    }

    /// How the tab a page is in stands with Agents. A page Cohelm hasn't
    /// seen inside a tab is private unless every tab is shared.
    pub fn state_of_page(&self, page: &str) -> TabState {
        let state = self.lock();
        match state.pages.get(page) {
            Some(tab) => state.state(tab),
            None if state.policy == TabPolicy::All => TabState::Shared,
            None => TabState::Private,
        }
    }

    /// Whether Chrome DevTools MCP may attach to this page outside a tab
    /// session. A page Cohelm hasn't seen inside a tab is allowed only when
    /// every tab is shared.
    pub fn page_allowed(&self, page: &str) -> bool {
        let state = self.lock();
        match state.pages.get(page) {
            Some(tab) => state.allowed(tab),
            None => state.policy == TabPolicy::All,
        }
    }

    /// Whether an Agent is working in the tab this page is in.
    pub fn working_in(&self, page: &str) -> bool {
        let state = self.lock();
        state
            .pages
            .get(page)
            .is_some_and(|tab| state.working.contains(tab))
    }

    /// Whether Chrome DevTools MCP may attach to a tab the browser offers
    /// it. A new tab an Agent asked for is shared, and so is a tab a shared
    /// page opened.
    pub fn admit(&self, info: &Value) -> bool {
        let Some(tab) = info["targetId"].as_str() else {
            return false;
        };
        let mut state = self.lock();
        if state.allowed(tab) {
            return true;
        }
        if state.taken.contains(tab) {
            return false;
        }
        let now = Instant::now();
        state
            .due
            .retain(|(_, when, _)| now.duration_since(*when) < OPENING);
        let url = info["url"].as_str().unwrap_or_default();
        let asked_for = state.due.iter().position(|(_, _, wanted)| {
            // A new tab has no address of its own until its page commits.
            url.is_empty() || url == "about:blank" || same_address(url, wanted)
        });
        let opened_by_shared = info["openerId"]
            .as_str()
            .and_then(|opener| state.pages.get(opener))
            .is_some_and(|opener| state.allowed(opener));
        if !(asked_for.is_some() || opened_by_shared) {
            return false;
        }
        if let Some(i) = asked_for {
            state.due.remove(i);
        }
        state.shared.insert(tab.to_owned());
        state.unshared.remove(tab);
        drop(state);
        self.changed();
        true
    }

    /// An Agent asked for a new tab at `url`, in the request `id`.
    pub fn agent_opening(&self, id: u64, url: &str) {
        let url = if url.is_empty() { "about:blank" } else { url };
        self.lock()
            .due
            .push_back((id, Instant::now(), url.to_owned()));
    }

    /// The new tab an Agent asked for in the request `id` didn't open.
    pub fn agent_open_failed(&self, id: u64) {
        self.lock().due.retain(|(asked, _, _)| *asked != id);
    }

    /// Chrome DevTools MCP went, so no new tab it asked for is still due.
    pub fn agents_gone(&self) {
        self.lock().due.clear();
    }

    /// Chrome DevTools MCP attached to a tab.
    pub fn attached(&self, tab: &str) {
        if self.lock().working.insert(tab.to_owned()) {
            self.changed();
        }
    }

    /// Chrome DevTools MCP let go of a tab.
    pub fn detached(&self, tab: &str) {
        if self.lock().working.remove(tab) {
            self.changed();
        }
    }

    /// A page Chrome DevTools MCP attached to inside a tab.
    pub fn learn_page(&self, page: &str, tab: &str) {
        let mut state = self.lock();
        if state.pages.get(page).is_some_and(|t| t == tab) {
            return;
        }
        state.pages.insert(page.to_owned(), tab.to_owned());
        drop(state);
        self.changed();
    }

    /// The tab a page is in, if Cohelm has seen it.
    pub fn tab_of(&self, page: &str) -> Option<String> {
        self.lock().pages.get(page).cloned()
    }

    /// What the browser says of a target as it opens or changes.
    pub fn seen(&self, info: &Value) {
        if info["type"] != "tab" {
            return;
        }
        let Some(tab) = info["targetId"].as_str() else {
            return;
        };
        let text = |key: &str| info[key].as_str().unwrap_or_default().to_owned();
        self.lock()
            .known
            .insert(tab.to_owned(), (text("title"), text("url")));
    }

    /// A target closed.
    pub fn gone(&self, target: &str) {
        let mut state = self.lock();
        let had = state.known.remove(target).is_some()
            | state.shared.remove(target)
            | state.unshared.remove(target)
            | state.taken.remove(target)
            | state.working.remove(target);
        let pages = state.pages.len();
        state
            .pages
            .retain(|page, tab| page != target && tab != target);
        let had = had || state.pages.len() != pages;
        drop(state);
        if had {
            self.changed();
        }
    }

    /// Do what the person asked about a tab, and say whether Agents may now
    /// work in it, as `(before, after)`. The bridge attaches or lets go to
    /// match, and Agents are told of the change.
    pub fn apply(&self, act: TabAct, tab: &str) -> (bool, bool) {
        let mut state = self.lock();
        let before = state.allowed(tab);
        let had_it = state.working.contains(tab);
        let title = state.title(tab);
        match act {
            TabAct::Share => {
                state.shared.insert(tab.to_owned());
                state.unshared.remove(tab);
            }
            TabAct::Unshare => {
                state.shared.remove(tab);
                state.unshared.insert(tab.to_owned());
                state.taken.remove(tab);
            }
            TabAct::TakeOver => {
                if before || state.taken.contains(tab) {
                    state.taken.insert(tab.to_owned());
                }
            }
            TabAct::HandBack => {
                state.taken.remove(tab);
            }
        }
        let after = state.allowed(tab);
        let note = match act {
            TabAct::Share | TabAct::HandBack if !before && after => Some(match act {
                TabAct::Share => format!(
                    "The person shared the tab “{title}” with you. Call list_pages to find it."
                ),
                _ => format!(
                    "The person handed back the tab “{title}”, as it now stands. Call list_pages \
                     to find it again; its page id may have changed. Look at the page again \
                     before you carry on, since they may have changed it."
                ),
            }),
            TabAct::TakeOver if before && had_it => Some(format!(
                "The person took over the tab “{title}”, so it's gone from list_pages and your \
                 steps there stop. Wait until they hand it back, then call list_pages again."
            )),
            TabAct::Unshare if before && had_it => Some(format!(
                "The person stopped sharing the tab “{title}”, so it's gone from list_pages. \
                 Don't ask for it unless they offer it again."
            )),
            _ => None,
        };
        if let Some(note) = note {
            state.note(note);
        }
        drop(state);
        self.changed();
        (before, after)
    }

    /// What Agents should hear since this session last called a tool. A new
    /// session hears only what happens from now on.
    pub fn notes_for(&self, session: &SessionId) -> Vec<String> {
        let mut state = self.lock();
        let last = state.last_note;
        if state.seen.len() >= MAX_SESSIONS
            && !state.seen.contains_key(session)
            && let Some(oldest) = state
                .seen
                .iter()
                .min_by_key(|(_, (_, call))| *call)
                .map(|(s, _)| s.clone())
        {
            // Forget the session that has gone longest without a call.
            state.seen.remove(&oldest);
        }
        state.calls += 1;
        let call = state.calls;
        let (seen, _) = state
            .seen
            .insert(session.clone(), (last, call))
            .unwrap_or((last, call));
        state
            .notes
            .iter()
            .filter(|(id, _)| *id > seen)
            .map(|(_, text)| text.clone())
            .collect()
    }

    /// How many of the person's open tabs with a web page in them Agents
    /// can't see and could ask for. A tab the person has taken over isn't
    /// counted: Agents were told to wait for it.
    pub fn hidden(&self) -> usize {
        let state = self.lock();
        state
            .known
            .iter()
            .filter(|(tab, (_, url))| {
                !crate::server::browser_own_page(url)
                    && !state.allowed(tab)
                    && !state.taken.contains(*tab)
            })
            .count()
    }

    /// The tabs as Cohelm's pages show them.
    pub fn to_json(&self) -> Value {
        let state = self.lock();
        let pages: serde_json::Map<String, Value> = state
            .pages
            .iter()
            .map(|(page, tab)| {
                (
                    page.clone(),
                    json!({
                        "state": state.state(tab).name(),
                        "working": state.working.contains(tab),
                    }),
                )
            })
            .collect();
        json!({
            "policy": match state.policy {
                TabPolicy::Chosen => "chosen",
                TabPolicy::All => "all",
            },
            "pages": pages,
        })
    }

    /// The pages Agents are working in now, for the toolbar's mark.
    pub fn working_pages(&self) -> Vec<String> {
        let state = self.lock();
        let mut pages: Vec<String> = state
            .pages
            .iter()
            .filter(|(_, tab)| state.working.contains(*tab))
            .map(|(page, _)| page.clone())
            .collect();
        pages.sort();
        pages
    }
}

/// Do what the person asked about the tab `page` is in.
pub(crate) async fn act(
    browser: &Asker,
    tabs: &Tabs,
    act: TabAct,
    page: &str,
) -> Result<(), String> {
    let tab = match tabs.tab_of(page) {
        Some(tab) => tab,
        None => find_tab(browser, page).await?,
    };
    tabs.learn_page(page, &tab);
    browser
        .act_on_tab(act, &tab)
        .await
        .map_err(|e| e.to_string())
}

/// Find the tab a page Chrome DevTools MCP hasn't seen is in, by looking
/// inside each tab with an address like the page's.
async fn find_tab(browser: &Asker, page: &str) -> Result<String, String> {
    let targets = browser
        .ask(
            "Target.getTargets",
            json!({ "filter": [{ "type": "tab" }, { "type": "page" }] }),
        )
        .await
        .map_err(|e| e.to_string())?;
    let infos: Vec<&Value> = targets["targetInfos"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let Some(url) = infos
        .iter()
        .find(|t| t["type"] == "page" && t["targetId"] == page)
        .map(|t| t["url"].clone())
    else {
        return Err("That tab has closed.".into());
    };
    // Tabs showing the same address first: the page is most likely there.
    let mut tabs: Vec<&Value> = infos
        .iter()
        .copied()
        .filter(|t| t["type"] == "tab")
        .collect();
    tabs.sort_by_key(|t| t["url"] != url);
    for tab in tabs {
        let Some(tab) = tab["targetId"].as_str() else {
            continue;
        };
        if holds(browser, tab, page).await {
            return Ok(tab.to_owned());
        }
    }
    Err("Cohelm couldn't find that tab.".into())
}

/// Whether `page` is the page in `tab`. The Helper attaches to the tab for
/// itself and asks to be told of what's inside, which the browser does at
/// once.
async fn holds(browser: &Asker, tab: &str, page: &str) -> bool {
    let mut events = browser.watch();
    let Ok(session) = browser.attach(tab).await else {
        return false;
    };
    let inside = async {
        browser
            .ask_in(
                &session,
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
            )
            .await
            .ok()?;
        tokio::time::timeout(LOOK_INSIDE, async {
            loop {
                let event = events.recv().await.ok()?;
                if event["sessionId"] == session.as_str()
                    && event["method"] == "Target.attachedToTarget"
                    && event["params"]["targetInfo"]["type"] == "page"
                {
                    return Some(event["params"]["targetInfo"]["targetId"] == page);
                }
            }
        })
        .await
        .ok()
        .flatten()
    };
    let found = inside.await.unwrap_or(false);
    let _ = browser
        .ask("Target.detachFromTarget", json!({ "sessionId": session }))
        .await;
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: &str, url: &str) -> Value {
        json!({ "targetId": id, "type": "tab", "url": url, "title": format!("Title {id}") })
    }

    #[test]
    fn only_chosen_tabs_are_admitted() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        assert!(!tabs.admit(&tab("T1", "https://bank.example")));
        tabs.apply(TabAct::Share, "T1");
        assert!(tabs.admit(&tab("T1", "https://bank.example")));
        tabs.apply(TabAct::TakeOver, "T1");
        assert!(!tabs.admit(&tab("T1", "https://bank.example")));
        assert_eq!(tabs.lock().state("T1"), TabState::TakenOver);
        tabs.apply(TabAct::HandBack, "T1");
        assert!(tabs.allowed("T1"));
        tabs.apply(TabAct::Unshare, "T1");
        assert!(!tabs.allowed("T1"));
    }

    #[test]
    fn every_tab_unless_kept_back() {
        let tabs = Tabs::new(TabPolicy::All);
        assert!(tabs.admit(&tab("T1", "https://example.com")));
        tabs.apply(TabAct::Unshare, "T1");
        assert!(!tabs.admit(&tab("T1", "https://example.com")));
        tabs.apply(TabAct::Share, "T1");
        assert!(tabs.allowed("T1"));
    }

    #[test]
    fn taking_over_a_private_tab_does_nothing() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        assert_eq!(tabs.apply(TabAct::TakeOver, "T1"), (false, false));
        assert_eq!(tabs.lock().state("T1"), TabState::Private);
        // Handing it back doesn't share it either.
        assert_eq!(tabs.apply(TabAct::HandBack, "T1"), (false, false));
    }

    #[test]
    fn agents_tabs_and_what_they_open_are_shared() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        // The person's new tab isn't the Agent's, even while one is due.
        tabs.agent_opening(1, "about:blank");
        assert!(!tabs.admit(&tab("Mine", "chrome://newtab/")));
        assert!(tabs.admit(&tab("Agents", "about:blank")));
        // Only one was due.
        assert!(!tabs.admit(&tab("Other", "about:blank")));
        tabs.learn_page("P", "Agents");
        let mut popup = tab("Popup", "https://example.com");
        popup["openerId"] = "P".into();
        assert!(tabs.admit(&popup));
        let mut from_private = tab("Popup2", "https://example.com");
        from_private["openerId"] = "Q".into();
        assert!(!tabs.admit(&from_private));
        // A request that failed is no longer due, and only that one.
        tabs.agent_opening(2, "about:blank");
        tabs.agent_opening(3, "https://example.com");
        tabs.agent_open_failed(2);
        assert!(tabs.admit(&tab("Asked", "https://example.com/")));
        assert!(!tabs.admit(&tab("Late", "about:blank")));
        // Nothing stays due once the Agents' connection goes.
        tabs.agent_opening(4, "");
        tabs.agents_gone();
        assert!(!tabs.admit(&tab("Mine2", "about:blank")));
    }

    #[test]
    fn a_busy_helper_forgets_only_the_quietest_session() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        let active: SessionId = "active".into();
        tabs.notes_for(&active);
        for i in 1..MAX_SESSIONS {
            tabs.notes_for(&format!("idle {i}").into());
        }
        tabs.notes_for(&active);
        tabs.seen(&tab("T1", "https://mail.example"));
        tabs.apply(TabAct::Share, "T1");
        tabs.notes_for(&"newcomer".into());
        assert_eq!(
            tabs.notes_for(&active).len(),
            1,
            "the active Agent still hears"
        );
    }

    #[test]
    fn a_tab_taken_over_isnt_one_to_ask_for() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        tabs.seen(&tab("T1", "https://mail.example"));
        tabs.seen(&tab("T2", "https://bank.example"));
        assert_eq!(tabs.hidden(), 2);
        tabs.apply(TabAct::Share, "T1");
        tabs.apply(TabAct::TakeOver, "T1");
        assert_eq!(tabs.hidden(), 1);
    }

    #[test]
    fn pages_outside_a_tab_session_follow_their_tab() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        assert!(!tabs.page_allowed("P1"), "unknown pages are private");
        tabs.learn_page("P1", "T1");
        assert!(!tabs.page_allowed("P1"));
        tabs.apply(TabAct::Share, "T1");
        assert!(tabs.page_allowed("P1"));
        let all = Tabs::new(TabPolicy::All);
        assert!(all.page_allowed("P2"));
    }

    #[test]
    fn agents_hear_of_changes_once() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        let (one, two): (SessionId, SessionId) = ("one".into(), "two".into());
        assert!(tabs.notes_for(&one).is_empty());
        tabs.seen(&tab("T1", "https://mail.example"));
        tabs.apply(TabAct::Share, "T1");
        tabs.attached("T1");
        tabs.apply(TabAct::TakeOver, "T1");
        let heard = tabs.notes_for(&one);
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(heard[0].contains("shared the tab “Title T1”"));
        assert!(heard[1].contains("took over"));
        assert!(tabs.notes_for(&one).is_empty(), "once each");
        // A session that starts now hears only what comes next.
        assert!(tabs.notes_for(&two).is_empty());
        tabs.apply(TabAct::HandBack, "T1");
        assert!(tabs.notes_for(&two)[0].contains("handed back"));
        assert!(tabs.notes_for(&one)[0].contains("handed back"));
    }

    #[test]
    fn hidden_counts_only_web_pages() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        tabs.seen(&tab("T1", "https://example.com"));
        tabs.seen(&tab("T2", "chrome://newtab/"));
        tabs.seen(&tab("T3", "https://shared.example"));
        tabs.apply(TabAct::Share, "T3");
        assert_eq!(tabs.hidden(), 1);
        tabs.gone("T1");
        assert_eq!(tabs.hidden(), 0);
    }

    #[test]
    fn pages_show_their_tabs_state() {
        let tabs = Tabs::new(TabPolicy::Chosen);
        tabs.learn_page("P1", "T1");
        assert_eq!(tabs.state_of_page("P1"), TabState::Private);
        assert_eq!(tabs.state_of_page("unseen"), TabState::Private);
        tabs.apply(TabAct::Share, "T1");
        tabs.attached("T1");
        assert!(tabs.working_in("P1"));
        assert_eq!(tabs.working_pages(), ["P1"]);
        let shown = tabs.to_json();
        assert_eq!(shown["pages"]["P1"]["state"], "shared");
        assert_eq!(shown["pages"]["P1"]["working"], true);
        tabs.detached("T1");
        assert!(tabs.working_pages().is_empty());
        assert_eq!(
            Tabs::new(TabPolicy::All).state_of_page("unseen"),
            TabState::Shared
        );
    }
}
