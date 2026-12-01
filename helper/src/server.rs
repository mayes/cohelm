use std::{
    collections::{BTreeSet, HashSet},
    net::SocketAddr,
    sync::Arc,
};

use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ProgressNotificationParam, ServerCapabilities,
        ServerConfig,
    },
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use std::time::Duration;

use axum::response::IntoResponse;
use rmcp::transport::streamable_http_server::session::SessionManager;

use tokio::task::JoinHandle;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    agents::{Agents, SessionId},
    backend::{self, Backend},
    background::{AgentMode, Background},
    bridge, browser,
    config::{HelperConfig, HelperError},
    history::{History, Outcome, Place},
    pages,
    pauses::{self, Answer, Need, Page, Pauses, Step, Verdict},
    settings::Settings,
    tabs::{self, TabAct, TabState, Tabs},
    updates::{self, Update},
};
use serde_json::Value;
use tokio::sync::watch;

/// How often the Agent is told it's still waiting at a Pause.
const STILL_WAITING: Duration = Duration::from_secs(10);

/// Tell the Agent its step is waiting for the person, while it waits, when
/// its client asked for progress.
fn tell_waiting(context: &RequestContext<RoleServer>, step: &Step) -> AbortOnDrop {
    let token = context.meta.get_progress_token();
    let peer = context.peer.clone();
    let message = format!("Waiting for the person to allow this: {}", step.describe());
    AbortOnDrop(tokio::spawn(async move {
        let Some(token) = token else {
            return;
        };
        let mut progress = 0.0;
        loop {
            let _ = peer
                .notify_progress(
                    ProgressNotificationParam::new(token.clone(), progress)
                        .with_message(message.clone()),
                )
                .await;
            progress += 1.0;
            tokio::time::sleep(STILL_WAITING).await;
        }
    }))
}

/// A task that stops when its handle is dropped, however the call that
/// started it ends.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn refusal(text: impl Into<String>) -> CallToolResponse {
    CallToolResult::error(vec![ContentBlock::text(text.into())]).into()
}

/// What the Helper learned of a step while it ran, for the history.
#[derive(Default)]
struct Seen {
    /// The page's address, when the step looked at it.
    url: Option<String>,
    /// Cohelm or the person kept the step from running.
    blocked: bool,
    /// A new page opened, or was to open, in a Background window.
    in_background: bool,
    /// The step was refused as one on the browser's own pages, which have
    /// no site.
    own_page: bool,
}

impl Seen {
    fn blocked(&mut self, response: CallToolResponse) -> CallToolResponse {
        self.blocked = true;
        response
    }
}

/// The pageId a tool call names, if any.
fn page_id_of(request: &CallToolRequestParams) -> Option<Value> {
    request
        .arguments
        .as_ref()
        .and_then(|args| args.get("pageId"))
        .cloned()
}

/// The name the Helper gives Agents, and checks for when a second Cohelm
/// finds its port taken.
pub const SERVER_NAME: &str = "cohelm";

/// How often the Helper checks which Agents' sessions have ended.
const PRUNE_EVERY: Duration = Duration::from_secs(2);

/// Serves Agents and passes their tool calls to the person's browser.
#[derive(Clone)]
struct Helper {
    backend: Arc<Backend>,
    agents: Arc<Agents>,
    /// How long a new Agent's call waits for the person, or None when
    /// nothing in Cohelm can ask them.
    approval_wait: Option<Duration>,
    pauses: Arc<Pauses>,
    /// How long a Pause waits for the person, or None when nothing in
    /// Cohelm can ask them.
    pause_wait: Option<Duration>,
    tabs: Arc<Tabs>,
    background: Arc<Background>,
    /// The person's settings, such as where Agents work until they pick.
    settings: Arc<Settings>,
    /// One new page opens at a time, so each opens where its Agent works.
    opening: Arc<tokio::sync::Mutex<()>>,
    history: Arc<History>,
}

impl ServerHandler for Helper {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.backend
            .list_tools(request)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        // Nothing reaches a tab until the person has allowed this Agent.
        let name = context.client_info().map(|c| c.name).unwrap_or_default();
        let session: Option<SessionId> = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|parts| parts.headers.get("mcp-session-id"))
            .and_then(|id| id.to_str().ok())
            .map(Into::into);
        if let Err(refusal) = self
            .agents
            .admit(&name, session.clone(), self.approval_wait)
            .await
        {
            return Ok(CallToolResult::error(vec![ContentBlock::text(refusal.to_string())]).into());
        }
        // From here on, the name as the person sees it.
        let name = crate::agents::name_of(&name).unwrap_or(name);
        let listing = request.name == "list_pages";
        self.background.doing(&name, &request.name);
        let mut response = self.run_tool(request, &name, &context).await?;
        // Tell the Agent what the person did about tabs since its last call.
        if let CallToolResponse::Complete(result) = &mut response {
            if listing {
                let hidden = self.tabs.hidden();
                if hidden > 0 {
                    result.content.push(ContentBlock::text(format!(
                        "Cohelm: {hidden} more of the person's tabs aren't shared with you. If you \
                         need one, ask the person to share it from Cohelm's toolbar button."
                    )));
                }
            }
            if let Some(session) = &session
                && self.agents.is_allowed(&name)
            {
                for note in self.tabs.notes_for(session) {
                    result
                        .content
                        .push(ContentBlock::text(format!("Cohelm: {note}")));
                }
            }
        }
        Ok(response)
    }
}

impl Helper {
    /// Run a tool call from an allowed Agent, through a Pause if it's risky,
    /// and keep it in the history.
    async fn run_tool(
        &self,
        request: CallToolRequestParams,
        name: &str,
        context: &RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let tool = request.name.to_string();
        let asked_for = request
            .arguments
            .as_ref()
            .and_then(|args| args.get("url"))
            .and_then(Value::as_str)
            .filter(|_| tool == "new_page" || tool == "navigate_page")
            .map(str::to_owned);
        let mut seen = Seen::default();
        let response = self.run_step(request, name, context, &mut seen).await;
        let outcome = match &response {
            _ if seen.blocked => Outcome::Blocked,
            Ok(CallToolResponse::Complete(result)) if result.is_error == Some(true) => {
                Outcome::Failed
            }
            Ok(_) => Outcome::Done,
            Err(_) => Outcome::Failed,
        };
        // The site the step went to, or was on; the place it was in.
        let site = asked_for
            .or(seen.url.clone())
            .filter(|_| !seen.own_page)
            .as_deref()
            .and_then(pauses::site);
        let place = self.place(name, seen.url.as_deref(), seen.in_background);
        self.history
            .action(name, &tool, site.as_deref(), place, outcome);
        response
    }

    /// Keep the person's answer to a Pause in the history.
    fn paused(&self, name: &str, step: &Step, seen: &Seen, answer: &str) {
        let says = format!("{name} wants to {}.", step.describe());
        let site = step
            .site
            .clone()
            .or_else(|| seen.url.as_deref().and_then(pauses::site));
        let place = self.place(name, seen.url.as_deref(), seen.in_background);
        self.history
            .pause(name, &says, site.as_deref(), place, answer);
    }

    /// Whether a step on the page at `url` was in one of the Agent's
    /// Background windows, or opened one.
    fn place(&self, name: &str, url: Option<&str>, in_background: bool) -> Place {
        if in_background || url.is_some_and(|u| self.background.has_window_at(name, u)) {
            Place::Background
        } else {
            Place::Tab
        }
    }

    /// Run a tool call's step, through a Pause if it's risky.
    async fn run_step(
        &self,
        request: CallToolRequestParams,
        name: &str,
        context: &RequestContext<RoleServer>,
        seen: &mut Seen,
    ) -> Result<CallToolResponse, McpError> {
        if let Some(reason) = refused(&request) {
            seen.own_page = true;
            return Ok(seen.blocked(refusal(reason)));
        }
        // Where a new page would open, as the Agent works when it asks.
        let opens_in = (request.name == "new_page").then(|| {
            self.agents
                .mode_picked(name)
                .unwrap_or_else(|| self.settings.agent_mode())
        });
        seen.in_background = opens_in == Some(AgentMode::Background);
        // The page the step is on, unless it lists pages or opens a new
        // one: for the history, and to keep Agents off the browser's own
        // pages, such as an import page the person opened, which an Agent
        // could otherwise reach in a shared tab.
        let on = if request.name != "list_pages" && opens_in.is_none() {
            let on = self.site_page(page_id_of(&request)).await;
            if on.url.as_deref().is_some_and(browser_own_page) {
                seen.own_page = true;
                return Ok(seen.blocked(refusal(
                    "That page is one of the browser's own, which are for the person, not Agents.",
                )));
            }
            Some(on)
        } else {
            None
        };
        // A risky step waits at a Pause until the person allows it.
        let page = match self.look(&request, on.clone()).await {
            Ok(page) => page,
            Err(reason) => return Ok(seen.blocked(refusal(reason))),
        };
        seen.url = page.url.clone().or_else(|| on.and_then(|on| on.url));
        match pauses::classify(&request, &page) {
            Verdict::Go => {}
            Verdict::Refuse(reason) => return Ok(seen.blocked(refusal(reason))),
            Verdict::Pause(step) => {
                let _telling = tell_waiting(context, &step);
                // An Agent that cancels the call, or is disconnected, takes
                // its Pause away with it.
                let answer = tokio::select! {
                    answer = self.pauses.hold(name, step.clone(), self.pause_wait) => answer,
                    () = context.ct.cancelled() => {
                        self.paused(name, &step, seen, "cancelled");
                        return Ok(seen.blocked(refusal(
                            "The call was cancelled, so this step was blocked.",
                        )));
                    }
                };
                self.paused(name, &step, seen, answer.name());
                let refused = match answer {
                    Answer::Allowed => None,
                    Answer::Blocked => Some(format!(
                        "The person blocked this step: {}. Don't try it again unless they ask you to.",
                        step.describe()
                    )),
                    Answer::TimedOut => Some(format!(
                        "Nobody answered the Pause in {} seconds, so this step was blocked: {}. \
                         Ask the person before trying it again.",
                        self.pause_wait.unwrap_or_default().as_secs(),
                        step.describe()
                    )),
                    Answer::CantAsk => Some(format!(
                        "This step was blocked because Cohelm can't ask the person here: {}.",
                        step.describe()
                    )),
                    Answer::Busy => Some(format!(
                        "This step was blocked because another step from you is already waiting \
                         for the person: {}. Wait for that answer first.",
                        step.describe()
                    )),
                };
                if let Some(refused) = refused {
                    return Ok(seen.blocked(refusal(refused)));
                }
                // Disconnected while the step waited: it doesn't run.
                if !self.agents.is_allowed(name) {
                    return Ok(seen.blocked(refusal(
                        "The person disconnected you, so this step was blocked.".to_owned(),
                    )));
                }
            }
        }
        // A new page opens where its Agent works. One opens at a time, held
        // only while it opens, after any Pause.
        let _opening = if opens_in.is_some() {
            let one_at_a_time = self.opening.clone().lock_owned().await;
            Some(
                self.background
                    .open_next_page(seen.in_background.then_some(name), one_at_a_time),
            )
        } else {
            None
        };
        self.backend
            .call_tool_once(request)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))
    }

    /// The page with `page_id`, or the selected one, as `list_pages` shows
    /// it: enough to name its site.
    async fn site_page(&self, page_id: Option<Value>) -> Page {
        let pages = self
            .backend
            .call_tool(CallToolRequestParams::new("list_pages"))
            .await
            .ok()
            .and_then(|result| result.structured_content);
        let id = page_id.as_ref().and_then(Value::as_i64);
        pages.map_or_else(Page::default, |pages| Page::from_pages(&pages, id))
    }

    /// Read what the Pause needs of the page a step is for. A step that
    /// touches an element gets a fresh snapshot of that page, which Chrome
    /// DevTools MCP then uses to find the element, so the step acts on
    /// what the person is asked about.
    async fn look(
        &self,
        request: &CallToolRequestParams,
        on: Option<Page>,
    ) -> Result<Page, String> {
        let page_id = page_id_of(request);
        match pauses::need(request) {
            Need::Nothing => Ok(Page::default()),
            // Only to name the site, so a failed look still pauses.
            Need::Site => match on {
                Some(on) => Ok(on),
                None => Ok(self.site_page(page_id).await),
            },
            Need::Snapshot => {
                let cant = "Cohelm couldn't read the page to check this step, so it didn't run";
                let mut args = serde_json::Map::new();
                args.insert("verbose".into(), true.into());
                if let Some(id) = page_id {
                    args.insert("pageId".into(), id);
                }
                let result = self
                    .backend
                    .call_tool(CallToolRequestParams::new("take_snapshot").with_arguments(args))
                    .await
                    .map_err(|e| format!("{cant}: {e}"))?;
                if result.is_error == Some(true) {
                    let said: Vec<_> = result
                        .content
                        .iter()
                        .filter_map(|c| c.as_text())
                        .map(|t| t.text.as_str())
                        .collect();
                    return Err(format!("{cant}: {}", said.join(" ")));
                }
                result
                    .structured_content
                    .as_ref()
                    .and_then(|content| content.get("snapshot"))
                    .map(Page::from_snapshot)
                    .ok_or_else(|| format!("{cant}."))
            }
        }
    }
}

/// Steps the Helper never passes to the browser, whatever the Agent asks.
fn refused(request: &CallToolRequestParams) -> Option<&'static str> {
    // Cohelm's own pages, where the person answers Cohelm, and the
    // browser's settings are the person's alone.
    let opens_own_page = request
        .arguments
        .as_ref()
        .and_then(|args| args.get("url"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(browser_own_page);
    if opens_own_page {
        return Some(
            "Cohelm's own pages and the browser's settings are for the person, not Agents.",
        );
    }
    let changes_identity = request.name == "emulate"
        && request
            .arguments
            .as_ref()
            .is_some_and(|args| args.get("userAgent").is_some_and(|v| !v.is_null()));
    changes_identity.then_some(
        "Cohelm keeps the browser's own user agent, so sites see plain Chrome. \
         Run emulate without userAgent.",
    )
}

/// Pages an Agent may not open: the browser's own and its extensions'.
/// The address is read as Chromium reads it, which drops tabs and newlines
/// anywhere and control characters and spaces at either end, and looks
/// inside wrappers such as `view-source:`.
pub(crate) fn browser_own_page(url: &str) -> bool {
    let read: String = url
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let mut url = read.trim_matches(|c: char| c <= ' ').to_ascii_lowercase();
    while let Some(inner) = ["view-source:", "filesystem:", "blob:"]
        .iter()
        .find_map(|wrapper| url.strip_prefix(wrapper))
    {
        url = inner.trim_start_matches(|c: char| c <= ' ').to_owned();
    }
    url != "about:blank"
        && [
            "chrome:",
            "chrome-extension:",
            "chrome-untrusted:",
            "chrome-search:",
            "devtools:",
            "about:",
        ]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

/// A running Helper. Calling [`RunningHelper::stop`] closes the browser and
/// waits for the Helper to shut down. Dropping it starts the same shutdown
/// without waiting; the browser is stopped outright if the program ends
/// first.
pub struct RunningHelper {
    /// Where Agents connect, for example `http://127.0.0.1:47600/mcp`.
    pub mcp_url: String,
    pub addr: SocketAddr,
    cancel: CancellationToken,
    task: JoinHandle<Result<(), HelperError>>,
    browser: bridge::Asker,
    control: Control,
    _stop_on_drop: DropGuard,
}

/// What the person can do about Agents, from Cohelm's pages or a test.
#[derive(Clone)]
pub(crate) struct Control {
    pub agents: Arc<Agents>,
    sessions: Arc<LocalSessionManager>,
    /// A newer Cohelm, once the Helper has seen one.
    pub update: Arc<watch::Sender<Option<Update>>>,
    pub pauses: Arc<Pauses>,
    pub tabs: Arc<Tabs>,
    pub background: Arc<Background>,
    /// The person's settings, such as where Agents work until they pick.
    pub settings: Arc<Settings>,
    /// What Agents did and how the person answered each Pause.
    pub history: Arc<History>,
}

impl Control {
    /// End an Agent's sessions at once and forget its approval.
    pub async fn disconnect(&self, name: &str) {
        let sessions = self.agents.disconnect(name);
        for session in sessions {
            let _ = self.sessions.close_session(&session).await;
        }
        // After the sessions close, so a step that reaches its Pause in
        // between is blocked too.
        self.pauses.block_agent(name);
    }

    /// Keep the connected list to sessions that are still open.
    async fn prune(&self) {
        let mut ended = HashSet::new();
        for session in self.agents.sessions() {
            if !self.sessions.has_session(&session).await.unwrap_or(false) {
                ended.insert(session);
            }
        }
        // Only sessions found ended: one that began while this looked is
        // live.
        self.agents.prune(|s| !ended.contains(s));
    }
}

impl RunningHelper {
    /// The Agents the person has allowed, declined or is asked about. The
    /// person answers in Cohelm's prompt; tests answer here.
    pub fn agents(&self) -> &Agents {
        &self.control.agents
    }

    /// End an Agent's sessions at once and forget its approval, as the
    /// person does from Cohelm's Agents list.
    pub async fn disconnect(&self, name: &str) {
        self.control.disconnect(name).await;
    }

    /// The Pauses waiting for the person. The person answers in Cohelm's
    /// prompt; tests answer here.
    pub fn pauses(&self) -> &Pauses {
        &self.control.pauses
    }

    /// Act on the tab a page is in, as the person does from Cohelm's
    /// toolbar button. `page` is the page's DevTools target id.
    pub async fn act_on_tab(&self, act: TabAct, page: &str) -> Result<(), String> {
        tabs::act(&self.browser, &self.control.tabs, act, page).await
    }

    /// How the tab a page is in stands with Agents.
    pub fn tab_state(&self, page: &str) -> TabState {
        self.control.tabs.state_of_page(page)
    }

    /// Whether an Agent is working in the tab a page is in, so Cohelm marks
    /// it.
    pub fn agent_working_in(&self, page: &str) -> bool {
        self.control.tabs.working_in(page)
    }

    /// What Agents did and how the person answered each Pause, as Cohelm
    /// keeps it on this computer.
    pub fn history(&self) -> &History {
        &self.control.history
    }

    /// Where Agents work until the person picks for one: their default from
    /// the Setup wizard, or the start-up setting.
    pub fn default_agent_mode(&self) -> AgentMode {
        self.control.settings.agent_mode()
    }

    /// The Background windows open now, as Cohelm's Agents list shows them:
    /// each with its page, Agent, title, address and what it's doing.
    pub fn background_windows(&self) -> serde_json::Value {
        self.control.background.to_json()
    }

    /// A newer Cohelm, if the Helper has seen one.
    pub fn update(&self) -> Option<Update> {
        self.control.update.borrow().clone()
    }

    /// Whether Cohelm's built-in extension is running in the browser.
    pub async fn extension_running(&self) -> Result<bool, HelperError> {
        self.probe().extension_running().await
    }

    /// A handle for asking about the browser while the Helper runs.
    pub fn probe(&self) -> BrowserProbe {
        BrowserProbe {
            browser: self.browser.clone(),
        }
    }

    /// Shut the Helper down and wait for it to finish.
    pub async fn stop(self) {
        self.cancel.cancel();
        let _ = self.task.await;
    }

    /// Wait until the Helper stops on its own: the person quit the browser,
    /// or Chrome DevTools MCP exited.
    pub async fn stopped(&mut self) -> Result<(), HelperError> {
        match (&mut self.task).await {
            Ok(result) => result,
            Err(e) => Err(HelperError::Devtools(e.to_string())),
        }
    }
}

/// Asks the browser about itself, apart from any Agent.
#[derive(Clone)]
pub struct BrowserProbe {
    browser: bridge::Asker,
}

impl BrowserProbe {
    /// Each target's type and the scheme of its address, for the log. No
    /// addresses, so the log holds nothing of where the person has been.
    pub async fn target_kinds(&self) -> Result<Vec<String>, HelperError> {
        let targets = self
            .browser
            .ask("Target.getTargets", serde_json::json!({}))
            .await?;
        Ok(targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| {
                let kind = t["type"].as_str().unwrap_or("?");
                let scheme = t["url"]
                    .as_str()
                    .and_then(|u| u.split_once(':'))
                    .map_or("", |(s, _)| s);
                format!("{kind} {scheme}")
            })
            .collect())
    }

    /// The DevTools target id of the first page whose address contains
    /// `part`. For tests.
    pub async fn page_target(&self, part: &str) -> Result<Option<String>, HelperError> {
        let targets = self
            .browser
            .ask("Target.getTargets", serde_json::json!({}))
            .await?;
        Ok(targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["type"] == "page" && t["url"].as_str().is_some_and(|u| u.contains(part)))
            .and_then(|t| t["targetId"].as_str())
            .map(str::to_owned))
    }

    /// The window a page is in, and its state, such as `normal` or
    /// `minimized`. For tests.
    pub async fn window_of(&self, page: &str) -> Result<(i64, String), HelperError> {
        let window = self
            .browser
            .ask(
                "Browser.getWindowForTarget",
                serde_json::json!({ "targetId": page }),
            )
            .await?;
        Ok((
            window["windowId"].as_i64().unwrap_or_default(),
            window["bounds"]["windowState"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        ))
    }

    /// Open one of Cohelm's own pages, such as `agents.html`, in a new
    /// window, as the person does from the toolbar. For tests.
    pub async fn open_cohelm_page(&self, page: &str) -> Result<(), HelperError> {
        self.browser
            .ask(
                "Target.createTarget",
                serde_json::json!({
                    "url": format!("chrome-extension://{}/{page}", crate::EXTENSION_ID),
                    "newWindow": true,
                }),
            )
            .await?;
        Ok(())
    }

    /// Run `script` in the open Cohelm page whose address ends with `page`,
    /// as the person would act there, and return what it gives back. For
    /// tests of Cohelm's pages; None when no such page is open or it
    /// hasn't loaded yet.
    pub async fn run_in_cohelm_page(
        &self,
        page: &str,
        script: &str,
    ) -> Result<Option<serde_json::Value>, HelperError> {
        let targets = self
            .browser
            .ask("Target.getTargets", serde_json::json!({}))
            .await?;
        let prefix = format!("chrome-extension://{}/", crate::EXTENSION_ID);
        let Some(target) = targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| {
                t["url"].as_str().is_some_and(|u| {
                    u.starts_with(&prefix)
                        && u.split(['?', '#'])
                            .next()
                            .is_some_and(|u| u.ends_with(page))
                })
            })
            .and_then(|t| t["targetId"].as_str())
        else {
            return Ok(None);
        };
        let target = target.to_owned();
        self.run_when_loaded(&target, &prefix, script).await
    }

    /// Run `script` in the first page whose address contains `part`, as
    /// that page's own script would. For tests; None when no such page is
    /// open or it hasn't loaded yet.
    pub async fn run_in_page(
        &self,
        part: &str,
        script: &str,
    ) -> Result<Option<serde_json::Value>, HelperError> {
        let Some(target) = self.page_target(part).await? else {
            return Ok(None);
        };
        self.run_when_loaded(&target, "", script).await
    }

    /// Run `script` in `target` once its document is at an address starting
    /// with `prefix` and has loaded.
    async fn run_when_loaded(
        &self,
        target: &str,
        prefix: &str,
        script: &str,
    ) -> Result<Option<serde_json::Value>, HelperError> {
        let session = self.browser.attach(target).await?;
        // The target can carry the page's address while the document is
        // still the blank one it starts with, without the extension's APIs.
        let ready = self
            .browser
            .ask_in(
                &session,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": format!(
                        "location.href.startsWith({prefix:?}) && document.readyState === 'complete'"
                    ),
                    "returnByValue": true,
                }),
            )
            .await
            .is_ok_and(|r| r["result"]["value"] == true);
        let result = if ready {
            self.browser
                .ask_in(
                    &session,
                    "Runtime.evaluate",
                    serde_json::json!({ "expression": script, "awaitPromise": true, "returnByValue": true }),
                )
                .await
        } else {
            Ok(serde_json::Value::Null)
        };
        let _ = self
            .browser
            .ask(
                "Target.detachFromTarget",
                serde_json::json!({ "sessionId": session }),
            )
            .await;
        let result = result?;
        if !ready {
            return Ok(None);
        }
        if let Some(thrown) = result.get("exceptionDetails") {
            return Err(HelperError::BrowserUnreachable(format!(
                "the page threw: {thrown}"
            )));
        }
        Ok(Some(result["result"]["value"].clone()))
    }

    /// Whether Cohelm's built-in extension is running in the browser.
    pub async fn extension_running(&self) -> Result<bool, HelperError> {
        let targets = self
            .browser
            .ask("Target.getTargets", serde_json::json!({}))
            .await?;
        let page = format!("chrome-extension://{}/", crate::EXTENSION_ID);
        Ok(targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["url"].as_str())
            .any(|url| url.starts_with(&page)))
    }
}

/// Whether a Cohelm Helper is serving Agents at `addr`, waiting up to `wait`
/// for one that is still starting. Used when a second Cohelm finds the port
/// taken, so it never hands pages to some other program.
pub async fn cohelm_at(addr: SocketAddr, wait: Duration) -> bool {
    let url = format!("http://{addr}/mcp");
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let attempt = tokio::time::timeout_at(
            deadline,
            ().serve(rmcp::transport::StreamableHttpClientTransport::from_uri(
                url.clone(),
            )),
        )
        .await;
        match attempt {
            Ok(Ok(client)) => {
                let named = client
                    .peer_info()
                    .and_then(|info| info.server_info.as_ref().map(|s| s.name == SERVER_NAME))
                    .unwrap_or(false);
                let _ = client.cancel().await;
                return named;
            }
            Ok(Err(_)) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            _ => return false,
        }
    }
}

/// How long Chrome DevTools MCP gets to start and reach the browser. The
/// first run may download it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(120);

/// Start the browser, attach to it and start serving Agents.
pub async fn start(config: HelperConfig) -> Result<RunningHelper, HelperError> {
    config.validate()?;
    // Take the port first, so a busy port fails before anything starts.
    let listener = match tokio::net::TcpListener::bind(config.listen).await {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            return Err(HelperError::AlreadyRunning(config.listen));
        }
        Err(e) => return Err(e.into()),
    };
    let addr = listener.local_addr()?;
    let tabs = Arc::new(Tabs::new(config.tabs));
    let background = Arc::new(Background::new());
    let mut bridge = bridge::start(
        browser::launch(&config.browser)?,
        tabs.clone(),
        background.clone(),
    )
    .await?;
    // Only this user can read the folder (it's created 0700). Chrome DevTools
    // MCP reads the file once on start, so it's removed as soon as the
    // browser answers.
    let private = tempfile::Builder::new()
        .prefix("cohelm-helper-")
        .tempdir()?;
    let devtools_config = backend::write_config(private.path(), &bridge.ws_url)?;
    let connected = tokio::time::timeout(
        CONNECT_TIMEOUT,
        backend::connect(&config.devtools, &devtools_config),
    )
    .await
    .unwrap_or_else(|_| {
        Err(HelperError::BrowserUnreachable(format!(
            "no answer within {} s",
            CONNECT_TIMEOUT.as_secs()
        )))
    });
    drop(private);
    let backend = match connected {
        Ok(backend) => Arc::new(backend),
        Err(e) => {
            bridge.close_browser().await;
            return Err(e);
        }
    };

    let browser = bridge.asker();
    let cancel = CancellationToken::new();
    let control = Control {
        agents: Agents::load(config.agents_file.clone()),
        sessions: Arc::new(LocalSessionManager::default()),
        update: Arc::new(watch::Sender::new(None)),
        pauses: Arc::new(Pauses::default()),
        tabs: tabs.clone(),
        background: background.clone(),
        settings: Arc::new(Settings::load(
            config.settings_file.clone(),
            config.agent_mode,
        )),
        history: Arc::new(History::load(config.history_file.clone())),
    };
    if let Some(check) = config.updates.clone() {
        tokio::spawn(updates::run(
            check,
            control.update.clone(),
            cancel.child_token(),
        ));
    }
    let can_ask = config.browser.extension_dir.is_some();
    let helper = Helper {
        backend: backend.clone(),
        agents: control.agents.clone(),
        approval_wait: can_ask.then_some(config.approval_wait),
        pauses: control.pauses.clone(),
        pause_wait: can_ask.then_some(config.pause_wait),
        tabs,
        background,
        settings: control.settings.clone(),
        opening: Arc::default(),
        history: control.history.clone(),
    };
    tokio::spawn(close_background_windows(
        browser.clone(),
        control.clone(),
        cancel.child_token(),
    ));
    let service: StreamableHttpService<Helper, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(helper.clone()),
        control.sessions.clone(),
        StreamableHttpServerConfig::default()
            // Host is checked against loopback by default; also refuse any
            // request a web page sends, since Agents don't send an Origin.
            .enforce_origin_validation()
            .with_cancellation_token(cancel.child_token()),
    );
    let mcp_url = format!("http://{addr}/mcp");
    if config.browser.extension_dir.is_some() {
        tokio::spawn(pages::run(
            browser.clone(),
            control.clone(),
            mcp_url.clone(),
            config.open_setup,
            cancel.child_token(),
        ));
    }
    let router = axum::Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn(only_this_computer));
    tokio::spawn({
        let control = control.clone();
        let cancel = cancel.clone();
        async move {
            while cancel
                .run_until_cancelled(tokio::time::sleep(PRUNE_EVERY))
                .await
                .is_some()
            {
                control.prune().await;
            }
        }
    });
    let task = tokio::spawn({
        let cancel = cancel.clone();
        async move {
            let server = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(cancel.clone().cancelled_owned());
            let watch = async {
                loop {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if backend.peer().is_transport_closed() {
                        return;
                    }
                }
            };
            let result = tokio::select! {
                served = server => served.map_err(HelperError::from),
                () = watch => {
                    tracing::error!("Chrome DevTools MCP exited; stopping the Helper");
                    Err(HelperError::DevtoolsClosed)
                }
                () = bridge.browser_exited() => {
                    tracing::info!("the browser closed; stopping the Helper");
                    Err(HelperError::BrowserClosed)
                }
            };
            cancel.cancel();
            bridge.close_browser().await;
            result
        }
    });
    Ok(RunningHelper {
        mcp_url,
        addr,
        _stop_on_drop: cancel.clone().drop_guard(),
        cancel,
        task,
        browser,
        control,
    })
}

/// Close each Background window whose Agent isn't connected: it finished,
/// its session ended, or the person disconnected it. Checked whenever the
/// Agents or the windows change, so a window that opens just as its Agent
/// goes is closed too.
async fn close_background_windows(
    browser: bridge::Asker,
    control: Control,
    cancel: CancellationToken,
) {
    let mut agents_changed = control.agents.watch();
    let mut windows_changed = control.background.watch();
    let mut closing: HashSet<String> = HashSet::new();
    loop {
        let connected: BTreeSet<String> = control.agents.snapshot().connected.into_iter().collect();
        let windows = control.background.windows();
        closing.retain(|page| windows.iter().any(|(p, _)| p == page));
        for (page, agent) in windows {
            if connected.contains(&agent) || !closing.insert(page.clone()) {
                continue;
            }
            tracing::info!("closing a Background window of {agent}, which has gone");
            let _ = browser
                .ask(
                    "Target.closeTarget",
                    serde_json::json!({ "targetId": page }),
                )
                .await;
        }
        let woke = cancel
            .run_until_cancelled(async {
                tokio::select! {
                    r = agents_changed.changed() => r,
                    r = windows_changed.changed() => r,
                }
            })
            .await;
        if woke.is_none_or(|r| r.is_err()) {
            return;
        }
    }
}

/// Refuse a connection from another machine. The Helper listens on loopback
/// only, so this holds even if that ever changed by mistake.
async fn only_this_computer(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<SocketAddr>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if !peer.ip().is_loopback() {
        tracing::warn!("refused a connection from {}", peer.ip());
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_cant_open_the_browsers_own_pages() {
        for url in [
            "chrome://settings",
            " CHROME-EXTENSION://dojelhkgldmdbffaafmofoilmbbacppo/about.html",
            "chrome-untrusted://print",
            "devtools://devtools/bundled/inspector.html",
            "about:settings",
            "chr\tome-extension://dojelhkgldmdbffaafmofoilmbbacppo/agents.html",
            "\u{1}chrome://settings",
            "view-source:chrome://settings",
            "view-source: blob:chrome-extension://x/y",
        ] {
            assert!(browser_own_page(url), "{url}");
        }
        for url in [
            "https://example.com",
            "about:blank",
            "http://chrome.example",
        ] {
            assert!(!browser_own_page(url), "{url}");
        }
    }
}
