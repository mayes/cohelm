//! Background windows: where an Agent works out of the person's sight, on
//! the same sessions (ADR 0010).
//!
//! Each new page an Agent opens while it works in the background opens in a
//! window of its own, minimized and behind the person's. Cohelm keeps a list
//! of them, with what each Agent is doing, so the person can bring one up and
//! take over. They close when their Agent goes.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard},
};

use serde_json::{Value, json};
use tokio::sync::watch;

/// Where an Agent works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentMode {
    /// In tabs the person can see.
    #[default]
    OnScreen,
    /// In Background windows.
    Background,
}

impl AgentMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::OnScreen => "onScreen",
            Self::Background => "background",
        }
    }
}

impl std::str::FromStr for AgentMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "onScreen" | "on-screen" => Ok(Self::OnScreen),
            "background" => Ok(Self::Background),
            other => Err(format!(
                "{other:?} isn't a place to work; use on-screen or background"
            )),
        }
    }
}

/// The Background windows open now, and the new one the next Agent call
/// opens, if it's in the background.
pub(crate) struct Background {
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

#[derive(Default)]
struct State {
    /// The Agent whose new page opens next, while it works in the
    /// background. Only one new page opens at a time.
    next: Option<String>,
    /// Requests for a Background window still waiting on the browser, by
    /// the relay's id, with the Agent each is for.
    opening: HashMap<u64, String>,
    /// Each Background window's page, with its Agent.
    windows: BTreeMap<String, Window>,
    /// The last step each Agent took, by tool name.
    doing: HashMap<String, String>,
    /// The title and address of pages the browser told of while a
    /// Background window was opening, as the window may be one of them.
    early: HashMap<String, (String, String)>,
}

struct Window {
    agent: String,
    title: String,
    url: String,
}

impl Background {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
            changed: watch::channel(()).0,
        }
    }

    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.changed.send_replace(());
    }

    /// The next new page opens in a Background window for `agent`, or on
    /// screen with None.
    fn next_page_for(&self, agent: Option<&str>) {
        self.lock().next = agent.map(str::to_owned);
    }

    /// Open the next new page for `agent` in a Background window, or on
    /// screen with None, while `held` keeps other new pages waiting. Until
    /// the guard drops, however the call ends.
    pub fn open_next_page<T>(self: &Arc<Self>, agent: Option<&str>, held: T) -> NextPage<T> {
        self.next_page_for(agent);
        NextPage {
            background: self.clone(),
            _held: held,
        }
    }

    /// A new page is being opened with `params`, in the relay's request
    /// `id`. Opens it in a Background window, minimized and behind the
    /// person's, when the Agent opening it works in the background.
    pub fn opening(&self, id: u64, params: &mut Value) {
        let mut state = self.lock();
        let Some(agent) = state.next.take() else {
            return;
        };
        if let Some(params) = params.as_object_mut() {
            params.insert("newWindow".into(), true.into());
            params.insert("windowState".into(), "minimized".into());
            params.insert("background".into(), true.into());
            params.insert("focus".into(), false.into());
        }
        state.opening.insert(id, agent);
    }

    /// The browser's answer to the request `id`.
    pub fn opened(&self, id: u64, answer: &Value) {
        let mut state = self.lock();
        let Some(agent) = state.opening.remove(&id) else {
            return;
        };
        let page = answer
            .pointer("/result/targetId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let early = page.as_ref().and_then(|p| state.early.remove(p));
        if state.opening.is_empty() {
            state.early.clear();
        }
        let Some(page) = page else {
            return;
        };
        tracing::info!("opened a Background window for {agent}");
        let (title, url) = early.unwrap_or_else(|| (String::new(), "about:blank".into()));
        state.windows.insert(page, Window { agent, title, url });
        drop(state);
        self.changed();
    }

    /// What the browser says of a page as it changes.
    pub fn seen(&self, info: &Value) {
        let Some(page) = info["targetId"].as_str() else {
            return;
        };
        let text = |key: &str| info[key].as_str().unwrap_or_default().to_owned();
        let (title, url) = (text("title"), text("url"));
        let mut state = self.lock();
        let Some(window) = state.windows.get_mut(page) else {
            if !state.opening.is_empty() && info["type"] == "page" {
                state.early.insert(page.to_owned(), (title, url));
            }
            return;
        };
        if window.title == title && window.url == url {
            return;
        }
        (window.title, window.url) = (title, url);
        drop(state);
        self.changed();
    }

    /// A page closed.
    pub fn gone(&self, page: &str) {
        let mut state = self.lock();
        state.early.remove(page);
        let Some(window) = state.windows.remove(page) else {
            return;
        };
        // What an Agent with no window left was doing is old news.
        if !state.windows.values().any(|w| w.agent == window.agent) {
            state.doing.remove(&window.agent);
        }
        drop(state);
        self.changed();
    }

    /// `agent` took a step with the tool `tool`.
    pub fn doing(&self, agent: &str, tool: &str) {
        let mut state = self.lock();
        if state.doing.get(agent).is_some_and(|t| t == tool) {
            return;
        }
        state.doing.insert(agent.to_owned(), tool.to_owned());
        let shown = state.windows.values().any(|w| w.agent == agent);
        drop(state);
        if shown {
            self.changed();
        }
    }

    /// The pages of `agent`'s Background windows.
    pub fn pages_of(&self, agent: &str) -> Vec<String> {
        self.lock()
            .windows
            .iter()
            .filter(|(_, w)| w.agent == agent)
            .map(|(page, _)| page.clone())
            .collect()
    }

    /// Whether `agent` has a Background window at `url`.
    pub fn has_window_at(&self, agent: &str, url: &str) -> bool {
        self.lock()
            .windows
            .values()
            .any(|w| w.agent == agent && w.url == url)
    }

    /// Each Background window's page, with its Agent.
    pub fn windows(&self) -> Vec<(String, String)> {
        self.lock()
            .windows
            .iter()
            .map(|(page, w)| (page.clone(), w.agent.clone()))
            .collect()
    }

    /// The Background windows as Cohelm's pages show them.
    pub fn to_json(&self) -> Value {
        let state = self.lock();
        Value::Array(
            state
                .windows
                .iter()
                .map(|(page, w)| {
                    json!({
                        "page": page,
                        "agent": w.agent,
                        "title": w.title,
                        "url": w.url,
                        "doing": state.doing.get(&w.agent).map(|t| step_name(t)),
                    })
                })
                .collect(),
        )
    }
}

/// While held, the next new page opens as asked; then new pages open on
/// screen again.
pub(crate) struct NextPage<T> {
    background: Arc<Background>,
    _held: T,
}

impl<T> Drop for NextPage<T> {
    fn drop(&mut self) {
        self.background.next_page_for(None);
    }
}

/// A tool's name as the person reads it: "navigate_page" is "navigate page".
fn step_name(tool: &str) -> String {
    tool.replace('_', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_agents_new_page_opens_minimized_in_its_own_window() {
        let background = Background::new();
        let mut on_screen = json!({ "url": "about:blank" });
        background.opening(1, &mut on_screen);
        assert_eq!(on_screen, json!({ "url": "about:blank" }), "left as asked");

        background.next_page_for(Some("helper"));
        let mut params = json!({ "url": "about:blank", "background": false });
        background.opening(2, &mut params);
        assert_eq!(params["newWindow"], true);
        assert_eq!(params["windowState"], "minimized");
        assert_eq!(params["background"], true);
        assert_eq!(params["focus"], false);
        // Only that one.
        let mut after = json!({ "url": "about:blank" });
        background.opening(3, &mut after);
        assert!(after.get("newWindow").is_none());

        background.opened(2, &json!({ "result": { "targetId": "P1" } }));
        background.opened(3, &json!({ "result": { "targetId": "P2" } }));
        assert_eq!(background.pages_of("helper"), ["P1"]);
        assert!(background.pages_of("other").is_empty());

        background
            .seen(&json!({ "targetId": "P1", "title": "Mail", "url": "https://mail.example" }));
        background.doing("helper", "navigate_page");
        assert_eq!(
            background.to_json(),
            json!([{ "page": "P1", "agent": "helper", "title": "Mail",
                     "url": "https://mail.example", "doing": "navigate page" }])
        );
        background.gone("P1");
        assert!(background.pages_of("helper").is_empty());
        background.next_page_for(Some("helper"));
        background.opening(4, &mut json!({}));
        background.opened(4, &json!({ "result": { "targetId": "P3" } }));
        assert_eq!(
            background.to_json()[0]["doing"],
            Value::Null,
            "what it did before its last window closed is old news"
        );
    }

    #[test]
    fn a_window_shows_what_the_browser_said_before_it_answered() {
        let background = Background::new();
        background.next_page_for(Some("helper"));
        background.opening(1, &mut json!({}));
        background.seen(&json!({ "targetId": "P1", "type": "page", "title": "Mail",
                                 "url": "https://mail.example" }));
        background.opened(1, &json!({ "result": { "targetId": "P1" } }));
        assert_eq!(background.to_json()[0]["title"], "Mail");
        assert_eq!(background.to_json()[0]["url"], "https://mail.example");
    }

    #[test]
    fn new_pages_open_on_screen_again_however_the_call_ends() {
        let background = Arc::new(Background::new());
        let held = background.open_next_page(Some("helper"), ());
        drop(held);
        let mut params = json!({});
        background.opening(1, &mut params);
        assert!(params.get("newWindow").is_none());
    }

    #[test]
    fn a_failed_open_leaves_no_window() {
        let background = Background::new();
        background.next_page_for(Some("helper"));
        background.opening(5, &mut json!({ "url": "about:blank" }));
        background.opened(5, &json!({ "error": { "message": "no" } }));
        assert!(background.pages_of("helper").is_empty());
    }

    #[test]
    fn places_to_work_read_as_the_setting_writes_them() {
        assert_eq!("on-screen".parse(), Ok(AgentMode::OnScreen));
        assert_eq!("background".parse(), Ok(AgentMode::Background));
        assert!("hidden".parse::<AgentMode>().is_err());
        assert_eq!(
            AgentMode::Background.name().parse(),
            Ok(AgentMode::Background)
        );
    }
}
