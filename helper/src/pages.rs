//! Cohelm's own pages in the browser: the prompts where the person allows or
//! declines a new Agent and answers a Pause, and the Agents list.
//!
//! The pages belong to Cohelm's built-in extension. The Helper reaches them
//! over its private DevTools pipe, not over the network: it attaches to each
//! Cohelm page it finds, gives the page a `cohelmSend` function to answer
//! through, and pushes it the lists with `cohelmReceive` (ADR 0007). No other
//! program on the computer can answer for the person this way, and Agents
//! can't open these pages.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    EXTENSION_ID,
    background::AgentMode,
    bridge::Asker,
    config::HelperError,
    plugins,
    server::Control,
    tabs::{self, TabAct},
    updates::Update,
};

/// The page that asks the person about a new Agent.
pub(crate) const PROMPT: &str = "allow.html";
/// The page that asks the person about a risky step.
pub(crate) const PAUSE: &str = "pause.html";
/// The function each Cohelm page answers through.
const BINDING: &str = "cohelmSend";
/// How often the Helper looks for Cohelm pages it hasn't seen opening.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How many times the Helper tries to reach a Cohelm page, about once a
/// second, before it gives up on it.
const MAX_TRIES: u32 = 10;
/// How many times, a tenth of a second apart, the Helper waits for one of
/// Cohelm's pages to load before running something in it.
const PAGE_TRIES: u32 = 30;
/// A Pause's notification is named for the page it waits in, as the
/// extension's worker names it.
const PAUSE_NOTIFICATION: &str = "pause:";
/// Once the toolbar button's mark has failed MAX_TRIES times, how many
/// looks go by between tries.
const MARK_SLOWER: u32 = 10;
/// How many looks the Setup wizard waits for the extension to open in.
const SETUP_TRIES: u32 = 60;

fn page_prefix() -> String {
    format!("chrome-extension://{EXTENSION_ID}/")
}

/// Keep Cohelm's pages up to date and act on what the person does there,
/// until `cancel`.
pub(crate) async fn run(
    browser: Asker,
    control: Control,
    mcp_url: String,
    open_setup: bool,
    cancel: CancellationToken,
) {
    let mut pages = Pages {
        browser: browser.clone(),
        control: control.clone(),
        mcp_url,
        attached: HashMap::new(),
        prompts: HashMap::new(),
        failed: HashMap::new(),
        worker: None,
        marked: None,
        mark_tries: 0,
        reading_history: HashSet::new(),
        plugin_problem: HashMap::new(),
        pair_problem: HashMap::new(),
    };
    // The first time Cohelm runs, the Setup wizard opens on its own.
    let mut setup_due = open_setup && !control.settings.setup_shown();
    let mut setup_tries = 0;
    let mut events = browser.watch();
    let mut changed = control.agents.watch();
    let mut update = control.update.subscribe();
    let mut paused = control.pauses.watch();
    let mut tabs_changed = control.tabs.watch();
    let mut windows_changed = control.background.watch();
    let mut history_changed = control.history.watch();
    let mut settings_changed = control.settings.watch();
    let mut plugins_changed = control.plugins.watch();
    let mut look = tokio::time::interval(LOOK_EVERY);
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            _ = look.tick() => {
                pages.look().await;
                // Again, in case the button missed a tab last time.
                pages.mark().await;
                if setup_due {
                    // Not for ever: without the extension it never opens.
                    setup_tries += 1;
                    setup_due = !pages.open_setup().await && setup_tries < SETUP_TRIES;
                }
            }
            seen = changed.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.agents_changed().await;
            }
            seen = paused.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.pauses_changed().await;
            }
            seen = update.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.mark_afresh().await;
                pages.push_all().await;
            }
            seen = tabs_changed.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.mark_afresh().await;
                pages.push_all().await;
            }
            seen = history_changed.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.history_changed().await;
            }
            seen = settings_changed.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.push_all().await;
            }
            seen = plugins_changed.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.push_all().await;
            }
            seen = windows_changed.changed() => {
                if seen.is_err() {
                    return;
                }
                pages.push_all().await;
            }
            event = events.recv() => match event {
                Ok(event) => pages.on_event(event).await,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => pages.look().await,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

struct Pages {
    browser: Asker,
    control: Control,
    mcp_url: String,
    /// Each Cohelm page the Helper is attached to, by target, with its
    /// session.
    attached: HashMap<String, String>,
    /// Prompt windows the Helper opened, by target, with what each asks
    /// about. Only these may answer it.
    prompts: HashMap<String, Prompt>,
    /// Targets the Helper couldn't attach to, with how many times it tried.
    failed: HashMap<String, u32>,
    /// The Helper's own session with the extension's background worker,
    /// which sets the toolbar button. Being attached keeps the worker
    /// running.
    worker: Option<String>,
    /// What the toolbar button shows now: whether an update is out, and the
    /// pages it marks as an Agent's.
    marked: Option<(bool, Vec<String>)>,
    /// Cohelm pages showing the history, which get it with each push.
    reading_history: HashSet<String>,
    /// Why the plugin folder a page last added couldn't be added, by page.
    plugin_problem: HashMap<String, String>,
    /// Why a page's pairing of a connect slot didn't take: the plugin and
    /// the reason.
    pair_problem: HashMap<String, (String, String)>,
    /// How many times in a row the button couldn't show what's wanted. The
    /// Helper stops asking after MAX_TRIES, until something changes.
    mark_tries: u32,
}

/// What a prompt window asks the person.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Prompt {
    /// Whether to allow this new Agent.
    Agent(String),
    /// Whether to allow this risky step.
    Pause(u64),
}

impl Pages {
    /// Find Cohelm pages that opened without the Helper hearing of it.
    async fn look(&mut self) {
        let Ok(targets) = self.browser.ask("Target.getTargets", json!({})).await else {
            return;
        };
        let all: Vec<&Value> = targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        // Gone means gone from the browser: a new prompt may not show its
        // address yet.
        let ids: HashSet<&str> = all.iter().filter_map(|t| t["targetId"].as_str()).collect();
        let open: Vec<String> = all
            .iter()
            .filter(|t| cohelm_page(t).is_some())
            .filter_map(|t| Some(t["targetId"].as_str()?.to_owned()))
            .collect();
        let gone: Vec<String> = self
            .attached
            .keys()
            .chain(self.prompts.keys())
            .filter(|id| !ids.contains(id.as_str()))
            .cloned()
            .collect();
        for target in gone {
            self.closed(&target).await;
        }
        for target in open {
            self.found(&target).await;
        }
    }

    async fn on_event(&mut self, event: Value) {
        let method = event["method"].as_str().unwrap_or_default();
        match method {
            "Target.targetCreated" | "Target.targetInfoChanged" => {
                let info = &event["params"]["targetInfo"];
                if let (Some(target), Some(_)) = (info["targetId"].as_str(), cohelm_page(info)) {
                    // Try again: a page that just loaded may answer now.
                    self.failed.remove(target);
                    self.found(target).await;
                } else if method == "Target.targetCreated" && background(info) {
                    self.mark_afresh().await;
                } else if let Some(target) = info["targetId"].as_str()
                    && info["type"] == "page"
                    && (self.attached.contains_key(target) || self.prompts.contains_key(target))
                {
                    // The person took a Cohelm tab to a website: what Cohelm
                    // gives its own pages isn't for that site.
                    self.left(target).await;
                }
            }
            "Target.targetDestroyed" => {
                if let Some(target) = event["params"]["targetId"].as_str() {
                    self.closed(target).await;
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(session) = event["params"]["sessionId"].as_str() {
                    self.attached.retain(|_, s| s != session);
                    if self.worker.as_deref() == Some(session) {
                        self.worker = None;
                        self.marked = None;
                    }
                }
            }
            "Runtime.bindingCalled" if event["params"]["name"] == BINDING => {
                let session = event["sessionId"].as_str().unwrap_or_default();
                let target = self
                    .attached
                    .iter()
                    .find(|(_, s)| *s == session)
                    .map(|(t, _)| t.clone());
                let said = event["params"]["payload"]
                    .as_str()
                    .and_then(|p| serde_json::from_str::<Value>(p).ok());
                let context = event["params"]["executionContextId"].clone();
                if let (Some(target), Some(said)) = (target, said)
                    && self.still_ours(session, context).await
                {
                    self.on_answer(&target, &said).await;
                }
            }
            _ => {}
        }
    }

    /// A Cohelm page is open: attach to it and give it the lists.
    async fn found(&mut self, target: &str) {
        let tries = self.failed.get(target).copied().unwrap_or(0);
        if self.attached.contains_key(target) || tries >= MAX_TRIES {
            return;
        }
        match self.attach(target).await {
            Ok(session) => {
                self.attached.insert(target.to_owned(), session);
                self.push(target).await;
            }
            Err(e) => {
                if tries + 1 == MAX_TRIES {
                    tracing::warn!("couldn't reach one of Cohelm's pages: {e}");
                }
                self.failed.insert(target.to_owned(), tries + 1);
            }
        }
    }

    async fn attach(&self, target: &str) -> Result<String, HelperError> {
        let session = self.browser.attach(target).await?;
        let ready = async {
            self.browser
                .ask_in(&session, "Runtime.enable", json!({}))
                .await?;
            self.browser
                .ask_in(&session, "Runtime.addBinding", json!({ "name": BINDING }))
                .await
        };
        if let Err(e) = ready.await {
            let _ = self
                .browser
                .ask("Target.detachFromTarget", json!({ "sessionId": session }))
                .await;
            return Err(e);
        }
        Ok(session)
    }

    /// A Cohelm page has gone to another address: stop talking to it.
    async fn left(&mut self, target: &str) {
        if let Some(session) = self.attached.get(target) {
            let _ = self
                .browser
                .ask("Target.detachFromTarget", json!({ "sessionId": session }))
                .await;
        }
        self.closed(target).await;
    }

    /// Whether the document that called the binding, in `context`, is still
    /// one of Cohelm's pages. The binding lasts across navigations, so a
    /// site in a Cohelm tab could call it before the Helper hears it left.
    async fn still_ours(&self, session: &str, context: Value) -> bool {
        self.browser
            .ask_in(
                session,
                "Runtime.evaluate",
                json!({
                    "expression": format!("location.href.startsWith({:?})", page_prefix()),
                    "contextId": context,
                    "returnByValue": true,
                }),
            )
            .await
            .is_ok_and(|r| r["result"]["value"] == true)
    }

    async fn history_changed(&self) {
        for target in &self.reading_history {
            self.push(target).await;
        }
    }

    async fn closed(&mut self, target: &str) {
        self.attached.remove(target);
        self.reading_history.remove(target);
        self.failed.remove(target);
        self.plugin_problem.remove(target);
        self.pair_problem.remove(target);
        // Closing the prompt without answering declines, for now: the Agent
        // is refused until Cohelm restarts or the person allows it from the
        // Agents list.
        match self.prompts.remove(target) {
            Some(Prompt::Agent(name)) if self.control.agents.snapshot().asking.contains(&name) => {
                self.control.agents.answer(&name, false);
            }
            // Closing a Pause without answering blocks the step.
            Some(Prompt::Pause(id)) => {
                self.control.pauses.answer(id, false);
                self.unnotify(target).await;
            }
            _ => {}
        }
    }

    async fn agents_changed(&mut self) {
        let asking = self.control.agents.snapshot().asking;
        // Close prompts that have been answered some other way.
        let answered: Vec<String> = self
            .prompts
            .iter()
            .filter(|(_, p)| matches!(p, Prompt::Agent(name) if !asking.contains(name)))
            .map(|(target, _)| target.clone())
            .collect();
        self.close_prompts(answered).await;
        for name in asking {
            let prompt = Prompt::Agent(name);
            if !self.prompts.values().any(|p| *p == prompt) {
                self.open_prompt(prompt).await;
            }
        }
        self.push_all().await;
    }

    async fn push_all(&self) {
        for target in self.attached.keys() {
            self.push(target).await;
        }
    }

    /// Mark Cohelm's toolbar button: on every tab while an update is out,
    /// and "AI" on each tab an Agent is working in, so the person sees both
    /// without opening the Agents list. The extension's background worker
    /// sets the button, when it's running.
    async fn mark(&mut self) {
        let wanted = (
            self.control.update.borrow().is_some(),
            self.control.tabs.working_pages(),
        );
        if self.marked.as_ref() == Some(&wanted) {
            return;
        }
        // After a few tries a second apart, one every few seconds.
        self.mark_tries += 1;
        if self.mark_tries > MAX_TRIES && !self.mark_tries.is_multiple_of(MARK_SLOWER) {
            return;
        }
        let expression = format!(
            "globalThis.cohelmMark?.({}) ?? false",
            json!({ "update": wanted.0, "working": wanted.1 })
        );
        // Only the worker puts "AI" back after a tab loads a page, so the
        // mark counts as done once the worker set it. While the worker is
        // stopped, any of Cohelm's open pages sets the button meanwhile.
        if self.in_worker(&expression).await {
            self.marked = Some(wanted);
            self.mark_tries = 0;
        } else {
            self.in_any_cohelm_page(&expression).await;
        }
    }

    /// Something the button shows may have changed: try marking it afresh.
    async fn mark_afresh(&mut self) {
        self.mark_tries = 0;
        self.mark().await;
    }

    /// The Helper's session with the extension's background worker, attached
    /// if it isn't yet.
    async fn worker(&mut self) -> Option<String> {
        if let Some(session) = &self.worker {
            return Some(session.clone());
        }
        let targets = self
            .browser
            .ask("Target.getTargets", json!({}))
            .await
            .ok()?;
        let worker = targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| background(t))
            .and_then(|t| t["targetId"].as_str())?
            .to_owned();
        let session = self.browser.attach(&worker).await.ok()?;
        self.worker = Some(session.clone());
        Some(session)
    }

    async fn pauses_changed(&mut self) {
        let waiting: HashSet<u64> = self.control.pauses.waiting().iter().map(|w| w.id).collect();
        let answered: Vec<String> = self
            .prompts
            .iter()
            .filter(|(_, p)| matches!(p, Prompt::Pause(id) if !waiting.contains(id)))
            .map(|(target, _)| target.clone())
            .collect();
        self.close_prompts(answered).await;
        for id in waiting {
            let prompt = Prompt::Pause(id);
            if !self.prompts.values().any(|p| *p == prompt) {
                self.open_prompt(prompt).await;
            }
        }
    }

    async fn close_prompts(&mut self, targets: Vec<String>) {
        for target in targets {
            self.prompts.remove(&target);
            self.unnotify(&target).await;
            let _ = self
                .browser
                .ask("Target.closeTarget", json!({ "targetId": target }))
                .await;
        }
    }

    async fn open_prompt(&mut self, prompt: Prompt) {
        let page = match prompt {
            Prompt::Agent(_) => PROMPT,
            Prompt::Pause(_) => PAUSE,
        };
        // A Pause for an Agent working in a Background window doesn't jump
        // onto the screen: it waits minimized and raises a notification,
        // which brings it up (ADR 0010).
        let quiet = match prompt {
            Prompt::Pause(id) => self
                .control
                .pauses
                .waiting()
                .into_iter()
                .find(|w| w.id == id)
                .filter(|w| !self.control.background.pages_of(&w.agent).is_empty()),
            Prompt::Agent(_) => None,
        };
        let mut params = json!({
            "url": format!("{}{page}", page_prefix()),
            "newWindow": true,
            "width": 440,
            "height": 400,
        });
        if quiet.is_some() {
            params["windowState"] = json!("minimized");
            params["background"] = json!(true);
        }
        let opened = self.browser.ask("Target.createTarget", params).await;
        match opened.map(|o| o["targetId"].as_str().map(str::to_owned)) {
            Ok(Some(target)) => {
                self.prompts.insert(target.clone(), prompt);
                self.found(&target).await;
                if let Some(waiting) = quiet {
                    let says = waiting.to_json()["says"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    self.notify(&target, &says).await;
                }
            }
            Ok(None) | Err(_) => {
                tracing::warn!("couldn't open Cohelm's prompt: {prompt:?}");
                // Nobody can answer a Pause that couldn't be shown.
                if let Prompt::Pause(id) = prompt {
                    self.control.pauses.answer(id, false);
                }
            }
        }
    }

    /// Raise a system notification for the Pause waiting in `target`;
    /// clicking it brings the Pause up. The extension's worker raises it;
    /// it can be stopped between events, so the Pause page raises it itself
    /// when the worker can't. If neither can, the Pause comes up on screen,
    /// as any Pause does (ADR 0010).
    async fn notify(&mut self, target: &str, says: &str) {
        let title = "Cohelm is waiting for you";
        let call = json!({ "page": target, "title": title, "message": says });
        if self
            .in_worker(&format!("globalThis.cohelmNotify?.({call})"))
            .await
        {
            return;
        }
        let options = json!({
            "type": "basic",
            "iconUrl": "icon.png",
            "title": title,
            "message": says,
            "priority": 2,
            "requireInteraction": true,
        });
        let id = json!(format!("{PAUSE_NOTIFICATION}{target}"));
        let raised = format!("chrome.notifications.create({id}, {options}).then(() => true)");
        if self.in_cohelm_page(target, &raised, PAGE_TRIES).await {
            return;
        }
        tracing::warn!("couldn't raise a notification for a Pause; bringing it up");
        self.bring_up(target).await;
    }

    /// Take away a Pause's notification, if it raised one.
    async fn unnotify(&mut self, target: &str) {
        let page = json!(target);
        if self
            .in_worker(&format!("globalThis.cohelmUnnotify?.({page})"))
            .await
        {
            return;
        }
        let id = json!(format!("{PAUSE_NOTIFICATION}{target}"));
        // Any of Cohelm's pages can, the Pause's own while it's open.
        let mut pages: Vec<String> = self.attached.keys().cloned().collect();
        pages.sort_by_key(|p| p != target);
        for page in pages {
            if self
                .in_cohelm_page(
                    &page,
                    &format!("chrome.notifications.clear({id}).then(() => true)"),
                    1,
                )
                .await
            {
                return;
            }
        }
    }

    /// Run `expression` in each of Cohelm's open pages that has loaded,
    /// until one gives true.
    async fn in_any_cohelm_page(&self, expression: &str) -> bool {
        let pages: Vec<String> = self.attached.keys().cloned().collect();
        for page in pages {
            if self.in_cohelm_page(&page, expression, 1).await {
                return true;
            }
        }
        false
    }

    /// Run `expression` in the Cohelm page `target` once it has loaded,
    /// looking `tries` times a tenth of a second apart; whether it gave
    /// true.
    async fn in_cohelm_page(&self, target: &str, expression: &str, tries: u32) -> bool {
        let guarded = format!(
            "location.href.startsWith({prefix:?}) && document.readyState === 'complete' \
             ? ({expression}) : null",
            prefix = page_prefix(),
        );
        for _ in 0..tries {
            let Some(session) = self.attached.get(target) else {
                return false;
            };
            let ran = self
                .browser
                .ask_in(
                    session,
                    "Runtime.evaluate",
                    json!({ "expression": guarded, "awaitPromise": true, "returnByValue": true }),
                )
                .await;
            match ran.map(|r| r["result"]["value"].clone()) {
                Ok(Value::Null) => tokio::time::sleep(Duration::from_millis(100)).await,
                Ok(value) => return value == true,
                Err(_) => return false,
            }
        }
        false
    }

    /// Bring the window holding `target` up on screen.
    async fn bring_up(&self, target: &str) {
        let Ok(window) = self
            .browser
            .ask("Browser.getWindowForTarget", json!({ "targetId": target }))
            .await
        else {
            return;
        };
        let _ = self
            .browser
            .ask(
                "Browser.setWindowBounds",
                json!({ "windowId": window["windowId"], "bounds": { "windowState": "normal" } }),
            )
            .await;
    }

    /// Run `expression` in the extension's background worker; whether it
    /// returned true.
    async fn in_worker(&mut self, expression: &str) -> bool {
        let Some(worker) = self.worker().await else {
            return false;
        };
        let ran = self
            .browser
            .ask_in(
                &worker,
                "Runtime.evaluate",
                json!({ "expression": expression, "awaitPromise": true, "returnByValue": true }),
            )
            .await;
        match ran {
            Ok(r) => r["result"]["value"] == true,
            // The session is gone, perhaps with news of it missed: attach
            // again next time.
            Err(_) => {
                self.worker = None;
                false
            }
        }
    }

    /// Open the Setup wizard in a tab of the person's window. True once
    /// it's open.
    async fn open_setup(&self) -> bool {
        // Not before the extension is running, or the tab would show an
        // error page instead.
        let running = self
            .browser
            .ask("Target.getTargets", json!({}))
            .await
            .is_ok_and(|targets| {
                targets["targetInfos"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(background))
            });
        if !running {
            return false;
        }
        self.browser
            .ask(
                "Target.createTarget",
                json!({ "url": format!("{}setup.html", page_prefix()) }),
            )
            .await
            .inspect(|_| self.control.settings.mark_setup_shown())
            .is_ok()
    }

    async fn on_answer(&mut self, target: &str, said: &Value) {
        let agents = self.control.agents.clone();
        if said["hello"] == true {
            if said["history"] == true {
                self.reading_history.insert(target.to_owned());
            }
            self.push(target).await;
        } else if let Some(dir) = said["addPlugin"].as_str() {
            match self.control.plugins.add(std::path::Path::new(dir.trim())) {
                Ok(_) => self.plugin_problem.remove(target),
                Err(problem) => self.plugin_problem.insert(target.to_owned(), problem),
            };
            self.push(target).await;
        } else if let Some(name) = said["approvePlugin"]["name"].as_str() {
            // What the page showed the person, so they approve what they saw.
            self.control
                .plugins
                .approve(name, &said["approvePlugin"]["manifest"]);
        } else if let (Some(name), Some(on)) = (
            said["turnPlugin"]["name"].as_str(),
            said["turnPlugin"]["on"].as_bool(),
        ) {
            self.control.plugins.turn(name, on);
        } else if let Some(name) = said["pairPlugin"]["name"].as_str() {
            let pairing = &said["pairPlugin"];
            let paired = plugins::Connect::new(
                pairing["url"].as_str().unwrap_or_default(),
                pairing["token"].as_str().unwrap_or_default(),
            )
            .map(|connect| self.control.plugins.set_connect(name, Some(connect)));
            match paired {
                Ok(_) => self.pair_problem.remove(target),
                Err(problem) => self
                    .pair_problem
                    .insert(target.to_owned(), (name.to_owned(), problem)),
            };
            self.push(target).await;
        } else if let Some(name) = said["unpairPlugin"].as_str() {
            self.control.plugins.set_connect(name, None);
        } else if let Some(name) = said["removePlugin"].as_str() {
            self.control.plugins.remove(name);
        } else if said["clearHistory"] == true {
            self.control.history.clear();
        } else if let Some(mode) = said["defaultMode"]
            .as_str()
            .and_then(|m| m.parse::<AgentMode>().ok())
        {
            self.control.settings.set_agent_mode(mode);
        } else if let Some(allow) = said["allow"].as_bool() {
            // A prompt answers for the one thing it asks about.
            if let Some(prompt) = self.prompts.remove(target) {
                self.unnotify(target).await;
                match prompt {
                    Prompt::Agent(name) => agents.answer(&name, allow),
                    Prompt::Pause(id) => self.control.pauses.answer(id, allow),
                }
                let _ = self
                    .browser
                    .ask("Target.closeTarget", json!({ "targetId": target }))
                    .await;
            }
        } else if let Some(name) = said["allowAgain"].as_str() {
            if agents.snapshot().declined.iter().any(|n| n == name) {
                agents.answer(name, true);
            }
        } else if let Some(name) = said["disconnect"].as_str() {
            self.control.disconnect(name).await;
        } else if let (Some(name), Some(mode)) = (
            said["mode"]["agent"].as_str(),
            said["mode"]["mode"]
                .as_str()
                .and_then(|m| m.parse::<AgentMode>().ok()),
        ) {
            // Only for an Agent the person has allowed: a name is no Agent
            // until then.
            if agents.snapshot().allowed.iter().any(|n| n == name) {
                agents.pick_mode(name, mode);
            }
        } else if let (Some(act), Some(page)) = (
            said["tab"]["act"].as_str().and_then(TabAct::named),
            said["tab"]["page"].as_str(),
        ) && let Err(e) = tabs::act(&self.browser, &self.control.tabs, act, page).await
        {
            tracing::warn!("couldn't do that to the tab: {e}");
        }
    }

    /// Give a Cohelm page the newest lists.
    async fn push(&self, target: &str) {
        let Some(session) = self.attached.get(target) else {
            return;
        };
        let update = self.control.update.borrow().as_ref().map(Update::to_json);
        let (asking, pause) = match self.prompts.get(target) {
            Some(Prompt::Agent(name)) => (Some(name.clone()), None),
            Some(Prompt::Pause(id)) => (
                None,
                self.control
                    .pauses
                    .waiting()
                    .into_iter()
                    .find(|w| w.id == *id)
                    .map(|w| w.to_json()),
            ),
            None => (None, None),
        };
        let mut state = json!({
            "asking": asking,
            "pause": pause,
            "update": update,
            "version": env!("CARGO_PKG_VERSION"),
            "agents": self.control.agents.snapshot().to_json(),
            "tabs": self.control.tabs.to_json(),
            "background": self.control.background.to_json(),
            "defaultMode": self.control.settings.agent_mode().name(),
            "defaultPicked": self.control.settings.agent_mode_picked(),
            "connect": connection_details(&self.mcp_url),
            "plugins": self.control.plugins.to_json(),
            "pluginProblem": self.plugin_problem.get(target),
            "pairProblem": self.pair_problem.get(target).map(|(plugin, problem)| json!({
                "plugin": plugin,
                "problem": problem,
            })),
        });
        if self.reading_history.contains(target) {
            state["history"] = self.control.history.to_json();
        }
        let _ = self
            .browser
            .ask_in(
                session,
                "Runtime.evaluate",
                json!({
                    "expression": format!(
                        "location.href.startsWith({prefix:?}) && globalThis.cohelmReceive \
                         && globalThis.cohelmReceive({state})",
                        prefix = page_prefix(),
                    ),
                }),
            )
            .await;
    }
}

/// The address and how to add it to common MCP clients, for the person to
/// copy.
pub(crate) fn connection_details(mcp_url: &str) -> Value {
    json!({
        "url": mcp_url,
        "claudeCode": format!("claude mcp add --transport http cohelm {mcp_url}"),
        "json": json!({ "mcpServers": { "cohelm": { "type": "http", "url": mcp_url } } })
            .to_string(),
    })
}

/// Whether the target is anything of Cohelm's extension, its background
/// worker included. Agents never attach to these.
pub(crate) fn cohelm_target(info: &Value) -> bool {
    info["url"]
        .as_str()
        .is_some_and(|url| url.starts_with(&page_prefix()))
}

/// Whether the target is Cohelm's background worker.
fn background(info: &Value) -> bool {
    info["type"] == "service_worker" && cohelm_target(info)
}

/// The page's address, if it's one of Cohelm's pages a person sees. The
/// extension's service worker isn't.
pub(crate) fn cohelm_page(info: &Value) -> Option<String> {
    let url = info["url"].as_str()?;
    (info["type"] != "service_worker" && url.starts_with(&page_prefix())).then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cohelms_pages_count() {
        let page = |kind: &str, url: &str| json!({ "type": kind, "url": url });
        let ours = format!("{}agents.html", page_prefix());
        assert!(cohelm_page(&page("page", &ours)).is_some());
        assert!(cohelm_page(&page("other", &ours)).is_some());
        assert!(
            cohelm_page(&page(
                "service_worker",
                &format!("{}background.js", page_prefix())
            ))
            .is_none()
        );
        assert!(cohelm_page(&page("page", "chrome-extension://another/agents.html")).is_none());
        assert!(cohelm_page(&page("page", "https://example.com")).is_none());
    }

    #[test]
    fn connection_details_name_the_address() {
        let details = connection_details("http://127.0.0.1:47600/mcp");
        assert_eq!(
            details["claudeCode"],
            "claude mcp add --transport http cohelm http://127.0.0.1:47600/mcp"
        );
        let config: Value = serde_json::from_str(details["json"].as_str().unwrap()).unwrap();
        assert_eq!(
            config["mcpServers"]["cohelm"]["url"],
            "http://127.0.0.1:47600/mcp"
        );
    }
}
