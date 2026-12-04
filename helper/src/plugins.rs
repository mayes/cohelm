//! Local plugins: MCP servers on the person's own computer that Cohelm starts
//! and offers to Agents beside its own tools (ADR 0013).
//!
//! A plugin is a folder with a `cohelm-plugin.json` manifest: its name,
//! version, how to start it and the sites it works on. The person points
//! Cohelm at the folder and approves it once. The Helper then starts it,
//! lists its tools to Agents, and gives it an address and a secret so it can
//! call Cohelm's own browser tools as `plugin:<name>`, on the person's
//! sessions, through the same Pause and history as any Agent, and only on its
//! manifest's sites. A change to the manifest needs the person's approval
//! again. Nothing here is ever sent off the computer.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, Tool},
    service::RunningService,
    transport::{ConfigureCommandExt, TokioChildProcess, which_command},
};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// The manifest file in a plugin's folder.
pub const MANIFEST: &str = "cohelm-plugin.json";
/// What a plugin is called when it uses Cohelm's tools, before its name.
pub const AGENT_PREFIX: &str = "plugin:";
/// Between a plugin's name and its tool's, in the names Agents see.
pub(crate) const TOOL_SEPARATOR: &str = "__";
/// How long a plugin has to start and list its tools.
const START_WAIT: Duration = Duration::from_secs(20);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What a plugin's folder says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    /// The program and its arguments. A program with a path is in the
    /// plugin's folder; one without is looked up as any command is.
    pub command: Vec<String>,
    /// The sites it works on, by host. A host covers its subdomains.
    pub sites: Vec<String>,
}

impl Manifest {
    /// Read and check the manifest in `dir`.
    pub fn read(dir: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(dir.join(MANIFEST))
            .map_err(|e| format!("can't read {MANIFEST} in {}: {e}", dir.display()))?;
        Self::parse(&text)
    }

    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let raw: Value =
            serde_json::from_str(text).map_err(|e| format!("{MANIFEST} isn't JSON: {e}"))?;
        let field = |key: &str| raw[key].as_str().map(str::trim).unwrap_or_default();
        let name = field("name").to_owned();
        if !valid_name(&name) {
            return Err(
                "a plugin's name is 1 to 32 lowercase letters, digits and dashes".to_owned(),
            );
        }
        let version = field("version").to_owned();
        if version.is_empty() || version.len() > 32 {
            return Err("a plugin needs a version".to_owned());
        }
        let strings = |key: &str| -> Vec<String> {
            raw[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        };
        let command = strings("command");
        if command.first().is_none_or(|p| p.trim().is_empty()) {
            return Err(
                "a plugin's command says how to start it, such as [\"node\", \"plugin.mjs\"]"
                    .to_owned(),
            );
        }
        let mut sites = Vec::new();
        for site in strings("sites") {
            let host = site.trim().trim_end_matches('.').to_ascii_lowercase();
            if host.is_empty()
                || !host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            {
                return Err(format!(
                    "{site:?} isn't a site's host, such as mail.example.com"
                ));
            }
            sites.push(host);
        }
        if sites.is_empty() {
            return Err("a plugin names the sites it works on".to_owned());
        }
        Ok(Self {
            name,
            version,
            command,
            sites,
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "version": self.version,
            "command": self.command,
            "sites": self.sites,
        })
    }

    /// Whether the web page at `url` is on one of this plugin's sites.
    pub fn covers_page(&self, url: &str) -> bool {
        reqwest::Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some_and(|h| self.covers(h))
        })
    }

    /// Whether `host` is one of this plugin's sites.
    pub fn covers(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.sites.iter().any(|site| {
            host == *site
                || host
                    .strip_suffix(site.as_str())
                    .is_some_and(|rest| rest.ends_with('.'))
        })
    }
}

fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Where Cohelm reaches a plugin's tool from, by the name Agents see.
pub(crate) fn split_tool(name: &str) -> Option<(&str, &str)> {
    name.split_once(TOOL_SEPARATOR)
        .filter(|(plugin, tool)| valid_name(plugin) && !tool.is_empty())
}

/// One plugin the person added.
#[derive(Debug, Clone)]
struct Entry {
    dir: PathBuf,
    manifest: Manifest,
    /// The manifest as the person approved it. A plugin whose manifest
    /// changed since waits for them again.
    approved: Option<Manifest>,
    on: bool,
    /// Why it isn't running, when it should be.
    problem: Option<String>,
    /// Why its folder can't be read now. It's kept, as last approved,
    /// until it can be or the person removes it.
    unreadable: Option<String>,
    /// Where its connect slot connects out to, if the person paired it.
    connect: Option<Connect>,
}

/// A plugin's connect slot, as the person paired it: the address Cohelm
/// connects out to and the token it pairs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Connect {
    pub(crate) url: String,
    pub(crate) token: String,
}

impl Connect {
    /// The person's pairing, if the address is one Cohelm connects out to:
    /// `wss://`, or `ws://` only to this computer.
    pub(crate) fn new(url: &str, token: &str) -> Result<Self, String> {
        let url = url.trim();
        let token = token.trim();
        let parsed = reqwest::Url::parse(url).map_err(|_| "that isn't an address".to_owned())?;
        let local = matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        match parsed.scheme() {
            "wss" => {}
            "ws" if local => {}
            "ws" => return Err("use a wss:// address, or ws:// only on this computer".to_owned()),
            _ => return Err("use a wss:// address".to_owned()),
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("leave the name and password out of the address".to_owned());
        }
        if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("paste the pairing token the service gave you".to_owned());
        }
        Ok(Self {
            url: url.to_owned(),
            token: token.to_owned(),
        })
    }

    /// The address's host, as the Plugins page shows it.
    pub(crate) fn host(&self) -> String {
        reqwest::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default()
    }
}

/// A connect slot that should be connected now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Slot {
    pub(crate) plugin: String,
    pub(crate) connect: Connect,
    /// The slot's own secret, to use Cohelm's tools as the plugin's slot.
    pub(crate) slot_token: String,
}

impl Entry {
    fn approved(&self) -> bool {
        self.approved.as_ref() == Some(&self.manifest)
    }

    fn wanted(&self) -> bool {
        self.approved() && self.on && self.unreadable.is_none()
    }
}

/// A plugin that is running, with what it was started as.
struct Running {
    client: Arc<RunningService<RoleClient, ()>>,
    tools: Vec<Tool>,
    /// Its secret, to use Cohelm's tools as itself.
    token: String,
    /// Its connect slot's secret, to use them as its slot.
    slot_token: String,
    dir: PathBuf,
    manifest: Manifest,
}

/// The plugins the person added, and those running.
pub(crate) struct Plugins {
    file: Option<PathBuf>,
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

/// The name a plugin's connect slot uses Cohelm's tools as.
fn slot_agent(plugin: &str, host: &str) -> String {
    format!("{AGENT_PREFIX}{plugin}{SLOT_SEPARATOR}{host}")
}

/// Between a plugin's name and its connect slot's host, in the slot's
/// name.
const SLOT_SEPARATOR: &str = " via ";

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    running: HashMap<String, Running>,
    /// How each plugin's connect slot stands, as the page shows it.
    links: HashMap<String, String>,
}

impl State {
    /// The entry `running` was started from, if it's still added, wanted
    /// and as it was approved then.
    fn entry_of(&self, name: &str, running: &Running) -> Option<&Entry> {
        self.entries.iter().find(|e| {
            e.manifest.name == name
                && e.wanted()
                && e.dir == running.dir
                && e.approved.as_ref() == Some(&running.manifest)
        })
    }

    /// The running plugin called `name`, if it still stands as started.
    fn current(&self, name: &str) -> Option<&Running> {
        let running = self.running.get(name)?;
        self.entry_of(name, running).map(|_| running)
    }
}

impl Plugins {
    /// The plugins kept in `file`, or in memory only with None. A folder
    /// whose manifest can't be read now is kept, waiting for the person.
    pub(crate) fn load(file: Option<PathBuf>) -> Self {
        let saved: Value = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let mut entries = Vec::new();
        for kept in saved["plugins"].as_array().into_iter().flatten() {
            let Some(dir) = kept["dir"].as_str().map(PathBuf::from) else {
                continue;
            };
            let approved = Manifest::parse(&kept["approved"].to_string()).ok();
            let connect = Connect::new(
                kept["connect"]["url"].as_str().unwrap_or_default(),
                kept["connect"]["token"].as_str().unwrap_or_default(),
            )
            .ok();
            let (manifest, unreadable) = match Manifest::read(&dir) {
                Ok(manifest) => (manifest, None),
                // Kept as last approved, so its approval and pairing aren't
                // lost to a folder that's away for now.
                Err(e) => match &approved {
                    Some(approved) => {
                        tracing::warn!("a plugin can't start: {e}");
                        (approved.clone(), Some(e))
                    }
                    None => {
                        tracing::warn!("a plugin that was never approved can't be read: {e}");
                        continue;
                    }
                },
            };
            entries.push(Entry {
                dir,
                manifest,
                approved,
                on: kept["on"] == true,
                problem: None,
                unreadable,
                connect,
            });
        }
        Self {
            file,
            state: Mutex::new(State {
                entries,
                running: HashMap::new(),
                links: HashMap::new(),
            }),
            changed: watch::channel(()).0,
        }
    }

    pub(crate) fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.save();
        self.changed.send_replace(());
    }

    /// The person points Cohelm at a plugin's folder. It does nothing until
    /// they approve it.
    pub(crate) fn add(&self, dir: &Path) -> Result<String, String> {
        if !dir.is_absolute() {
            return Err("give the plugin folder's full path".to_owned());
        }
        let manifest = Manifest::read(dir)?;
        let name = manifest.name.clone();
        {
            let mut state = self.lock();
            if state.entries.iter().any(|e| e.manifest.name == name) {
                return Err(format!("a plugin called {name} is already added"));
            }
            state.entries.push(Entry {
                dir: dir.to_owned(),
                manifest,
                approved: None,
                on: false,
                problem: None,
                unreadable: None,
                connect: None,
            });
        }
        tracing::info!("the person added the plugin {name}");
        self.changed();
        Ok(name)
    }

    /// The person approves the plugin as they saw it on the Plugins page,
    /// and turns it on. If the folder says something else now, nothing is
    /// approved: the page shows the new manifest for them to look at.
    pub(crate) fn approve(&self, name: &str, seen: &Value) -> bool {
        let Ok(seen) = Manifest::parse(&seen.to_string()) else {
            return false;
        };
        let mut state = self.lock();
        let Some(entry) = state.entries.iter_mut().find(|e| e.manifest.name == name) else {
            return false;
        };
        let approved = match Manifest::read(&entry.dir) {
            Ok(manifest) if manifest == seen => {
                entry.approved = Some(manifest.clone());
                entry.manifest = manifest;
                entry.on = true;
                entry.problem = None;
                entry.unreadable = None;
                true
            }
            Ok(manifest) if manifest.name == name => {
                // Show what's there now; it needs a fresh look.
                entry.manifest = manifest;
                false
            }
            Ok(_) => {
                entry.problem = Some("its manifest names another plugin now".to_owned());
                false
            }
            Err(e) => {
                entry.problem = Some(e);
                false
            }
        };
        drop(state);
        if approved {
            tracing::info!("the person approved the plugin {name}");
        }
        self.changed();
        approved
    }

    /// The person turns an approved plugin on or off.
    pub(crate) fn turn(&self, name: &str, on: bool) {
        if let Some(entry) = self
            .lock()
            .entries
            .iter_mut()
            .find(|e| e.manifest.name == name)
        {
            entry.on = on;
            // Turned on again, it gets another try.
            if on {
                entry.problem = None;
            }
        }
        self.changed();
    }

    /// The person removes a plugin. Its folder stays as it is.
    pub(crate) fn remove(&self, name: &str) {
        self.lock().entries.retain(|e| e.manifest.name != name);
        tracing::info!("the person removed the plugin {name}");
        self.changed();
    }

    /// The person pairs a plugin's connect slot, or unpairs it with None.
    pub(crate) fn set_connect(&self, name: &str, connect: Option<Connect>) -> bool {
        let mut state = self.lock();
        let Some(entry) = state.entries.iter_mut().find(|e| e.manifest.name == name) else {
            return false;
        };
        let paired = connect.is_some();
        entry.connect = connect;
        if !paired {
            state.links.remove(name);
        }
        drop(state);
        tracing::info!(
            "the person {} the plugin {name}'s connect slot",
            if paired { "paired" } else { "unpaired" }
        );
        self.changed();
        true
    }

    /// The connect slots that should be connected: those of running
    /// plugins the person paired.
    pub(crate) fn slots(&self) -> Vec<Slot> {
        let state = self.lock();
        state
            .entries
            .iter()
            .filter_map(|e| {
                let running = state.current(&e.manifest.name)?;
                Some(Slot {
                    plugin: e.manifest.name.clone(),
                    connect: e.connect.clone()?,
                    slot_token: running.slot_token.clone(),
                })
            })
            .collect()
    }

    /// How a plugin's connect slot stands now, or None once it's closed.
    pub(crate) fn set_link(&self, name: &str, link: Option<String>) {
        let mut state = self.lock();
        let changed = match link {
            Some(link) => state.links.insert(name.to_owned(), link.clone()) != Some(link),
            None => state.links.remove(name).is_some(),
        };
        drop(state);
        if changed {
            self.changed.send_replace(());
        }
    }

    /// The plugin, or its connect slot, whose secret this is, as Cohelm
    /// names it to the person. Only a plugin still added, approved and on,
    /// as it was started, answers to its secret.
    pub(crate) fn agent_with_token(&self, token: &str) -> Option<String> {
        let state = self.lock();
        state.running.iter().find_map(|(name, r)| {
            let entry = state.entry_of(name, r)?;
            if constant_time_eq(r.token.as_bytes(), token.as_bytes()) {
                Some(format!("{AGENT_PREFIX}{name}"))
            } else if constant_time_eq(r.slot_token.as_bytes(), token.as_bytes()) {
                Some(slot_agent(name, &entry.connect.as_ref()?.host()))
            } else {
                None
            }
        })
    }

    /// The names the running plugins, and their connect slots, use
    /// Cohelm's tools as.
    pub(crate) fn running_agents(&self) -> std::collections::BTreeSet<String> {
        let state = self.lock();
        state
            .running
            .iter()
            .filter_map(|(name, r)| state.entry_of(name, r))
            .flat_map(|e| {
                let name = &e.manifest.name;
                [
                    Some(format!("{AGENT_PREFIX}{name}")),
                    e.connect.as_ref().map(|c| slot_agent(name, &c.host())),
                ]
            })
            .flatten()
            .collect()
    }

    /// The manifest the plugin that uses Cohelm as `agent` was started
    /// with, itself or through its connect slot.
    pub(crate) fn manifest_of_agent(&self, agent: &str) -> Option<Manifest> {
        let name = agent.strip_prefix(AGENT_PREFIX)?;
        let name = name
            .split_once(SLOT_SEPARATOR)
            .map_or(name, |(name, _)| name);
        let state = self.lock();
        state.current(name).map(|r| r.manifest.clone())
    }

    /// The running plugins' tools, as Agents see them.
    pub(crate) fn tools(&self) -> Vec<Tool> {
        let state = self.lock();
        let mut tools: Vec<Tool> = state
            .running
            .iter()
            .filter(|(plugin, running)| state.entry_of(plugin, running).is_some())
            .flat_map(|(plugin, running)| {
                running.tools.iter().map(move |tool| {
                    let mut tool = tool.clone();
                    tool.name = format!("{plugin}{TOOL_SEPARATOR}{}", tool.name).into();
                    tool.description = Some(
                        format!(
                            "From the local plugin {plugin}. {}",
                            tool.description.as_deref().unwrap_or_default()
                        )
                        .into(),
                    );
                    tool
                })
            })
            .collect();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools
    }

    /// Whether the running `plugin` has `tool`.
    pub(crate) fn has_tool(&self, plugin: &str, tool: &str) -> bool {
        self.lock()
            .current(plugin)
            .is_some_and(|r| r.tools.iter().any(|t| t.name == tool))
    }

    /// Run `tool` of the running `plugin`, or None if there's no such tool.
    pub(crate) async fn call(
        &self,
        plugin: &str,
        tool: &str,
        arguments: Option<serde_json::Map<String, Value>>,
    ) -> Option<Result<CallToolResult, String>> {
        let client = {
            let state = self.lock();
            let running = state.current(plugin)?;
            running
                .tools
                .iter()
                .any(|t| t.name == tool)
                .then(|| running.client.clone())?
        };
        let mut request = CallToolRequestParams::new(tool.to_owned());
        if let Some(arguments) = arguments {
            request = request.with_arguments(arguments);
        }
        Some(client.call_tool(request).await.map_err(|e| e.to_string()))
    }

    /// What Cohelm's Plugins page shows.
    pub(crate) fn to_json(&self) -> Value {
        let state = self.lock();
        Value::Array(
            state
                .entries
                .iter()
                .map(|entry| {
                    let running = state.current(&entry.manifest.name);
                    json!({
                        "name": entry.manifest.name,
                        "version": entry.manifest.version,
                        "dir": entry.dir.display().to_string(),
                        "command": entry.manifest.command,
                        "sites": entry.manifest.sites,
                        "approved": entry.approved(),
                        "changed": entry.approved.is_some() && !entry.approved(),
                        "on": entry.on,
                        "running": running.is_some(),
                        "tools": running
                            .map(|r| r.tools.iter().map(|t| t.name.to_string()).collect::<Vec<_>>())
                            .unwrap_or_default(),
                        "problem": entry.unreadable.as_ref().or(entry.problem.as_ref()),
                        "connect": entry.connect.as_ref().map(|c| json!({
                            "host": c.host(),
                            "link": state.links.get(&entry.manifest.name),
                        })),
                    })
                })
                .collect(),
        )
    }

    /// Start the plugins that should run and stop the rest.
    async fn settle(&self, mcp_url: &str) {
        self.reread();
        let (to_start, to_stop): (Vec<Entry>, Vec<String>) = {
            let state = self.lock();
            let to_start = state
                .entries
                .iter()
                .filter(|e| {
                    e.wanted()
                        && e.problem.is_none()
                        && !state.running.contains_key(&e.manifest.name)
                })
                .cloned()
                .collect();
            let to_stop = state
                .running
                .iter()
                .filter(|(name, running)| state.entry_of(name, running).is_none())
                .map(|(name, _)| name.clone())
                .collect();
            (to_start, to_stop)
        };
        for name in to_stop {
            if let Some(running) = self.lock().running.remove(&name) {
                tracing::info!("stopping the plugin {name}");
                running.client.cancellation_token().cancel();
            }
            self.changed.send_replace(());
        }
        for entry in to_start {
            let name = entry.manifest.name.clone();
            match start(&entry, mcp_url).await {
                Ok(running) => {
                    tracing::info!(
                        "started the plugin {name}, with {} tools",
                        running.tools.len()
                    );
                    let mut state = self.lock();
                    // Turned off, removed or changed while it started.
                    if state.entry_of(&name, &running).is_some() {
                        state.running.insert(name, running);
                    } else {
                        running.client.cancellation_token().cancel();
                    }
                }
                Err(problem) => {
                    tracing::warn!("the plugin {name} didn't start: {problem}");
                    if let Some(e) = self
                        .lock()
                        .entries
                        .iter_mut()
                        .find(|e| e.manifest.name == name)
                    {
                        e.problem = Some(problem);
                    }
                }
            }
            self.changed.send_replace(());
        }
        // A plugin that quit stops counting as running.
        let quit: Vec<String> = self
            .lock()
            .running
            .iter()
            .filter(|(_, r)| r.client.is_closed())
            .map(|(name, _)| name.clone())
            .collect();
        for name in quit {
            self.lock().running.remove(&name);
            if let Some(e) = self
                .lock()
                .entries
                .iter_mut()
                .find(|e| e.manifest.name == name)
            {
                e.problem = Some("it quit".to_owned());
            }
            self.changed.send_replace(());
        }
    }

    /// Read each manifest again, so a plugin whose folder changed waits for
    /// the person, and one whose folder is away stops until it's back.
    fn reread(&self) {
        let dirs: Vec<(String, PathBuf)> = self
            .lock()
            .entries
            .iter()
            .map(|e| (e.manifest.name.clone(), e.dir.clone()))
            .collect();
        let mut changed = false;
        for (name, dir) in dirs {
            let read = Manifest::read(&dir);
            let mut state = self.lock();
            let Some(entry) = state.entries.iter_mut().find(|e| e.manifest.name == name) else {
                continue;
            };
            match read {
                Ok(manifest) if manifest.name == name => {
                    if entry.manifest != manifest || entry.unreadable.is_some() {
                        tracing::info!("the plugin {name}'s folder changed");
                        entry.manifest = manifest;
                        entry.unreadable = None;
                        changed = true;
                    }
                }
                Ok(_) => {
                    let why = "its manifest names another plugin now".to_owned();
                    if entry.unreadable.as_ref() != Some(&why) {
                        entry.unreadable = Some(why);
                        changed = true;
                    }
                }
                Err(e) => {
                    if entry.unreadable.as_ref() != Some(&e) {
                        tracing::warn!("the plugin {name} can't be read: {e}");
                        entry.unreadable = Some(e);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.changed.send_replace(());
        }
    }

    /// Stop every plugin.
    fn stop_all(&self) {
        for (_, running) in self.lock().running.drain() {
            running.client.cancellation_token().cancel();
        }
    }

    /// Keep the added folders and the person's answers, through a new file
    /// so a crash never leaves half of one.
    fn save(&self) {
        let Some(path) = &self.file else {
            return;
        };
        let text = json!({
            "plugins": self.lock().entries.iter().map(|e| json!({
                "dir": e.dir.display().to_string(),
                "approved": e.approved.as_ref().map(Manifest::to_json),
                "on": e.on,
                "connect": e.connect.as_ref().map(|c| json!({ "url": c.url, "token": c.token })),
            })).collect::<Vec<_>>(),
        })
        .to_string();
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
            tracing::warn!("couldn't save the plugins to {}: {e}", path.display());
        }
    }
}

/// Start a plugin and list its tools.
async fn start(entry: &Entry, mcp_url: &str) -> Result<Running, String> {
    let (program, args) = entry.manifest.command.split_first().ok_or("no command")?;
    let command = if program.contains('/') || program.contains('\\') {
        let path = entry.dir.join(program);
        if !path.starts_with(&entry.dir) || program.contains("..") {
            return Err("its program has to be in its folder".to_owned());
        }
        tokio::process::Command::new(path)
    } else {
        which_command(program).map_err(|e| format!("can't find {program}: {e}"))?
    };
    let token = new_token()?;
    let slot_token = new_token()?;
    let transport = TokioChildProcess::new(command.configure(|cmd| {
        cmd.args(args)
            .current_dir(&entry.dir)
            .env("COHELM_MCP_URL", mcp_url)
            .env("COHELM_PLUGIN_TOKEN", &token)
            .env("COHELM_PLUGIN_NAME", &entry.manifest.name)
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
    }))
    .map_err(|e| e.to_string())?;
    let started = tokio::time::timeout(START_WAIT, async {
        let client = ().serve(transport).await.map_err(|e| e.to_string())?;
        let tools = client.list_all_tools().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((client, tools))
    })
    .await
    .map_err(|_| format!("no answer within {} s", START_WAIT.as_secs()))??;
    let (client, tools) = started;
    Ok(Running {
        client: Arc::new(client),
        tools: tools
            .into_iter()
            .filter(|t| !t.name.contains(TOOL_SEPARATOR))
            .collect(),
        token,
        slot_token,
        dir: entry.dir.clone(),
        manifest: entry.manifest.clone(),
    })
}

/// A new secret for a plugin to call Cohelm with.
fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Keep the plugins that should run running, until `cancel`.
pub(crate) async fn run(plugins: Arc<Plugins>, mcp_url: String, cancel: CancellationToken) {
    let mut changed = plugins.watch();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    loop {
        plugins.settle(&mcp_url).await;
        let woke = cancel
            .run_until_cancelled(async {
                tokio::select! {
                    r = changed.changed() => r.is_ok(),
                    _ = check.tick() => true,
                }
            })
            .await;
        if woke != Some(true) {
            plugins.stop_all();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "name": "sample",
        "version": "0.1.0",
        "command": ["node", "plugin.mjs"],
        "sites": ["example.com", "Mail.Example.org."]
    }"#;

    #[test]
    fn a_manifest_says_what_the_plugin_is_and_where_it_works() {
        let manifest = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(manifest.name, "sample");
        assert_eq!(manifest.command, ["node", "plugin.mjs"]);
        assert_eq!(manifest.sites, ["example.com", "mail.example.org"]);
        assert!(manifest.covers("example.com"));
        assert!(manifest.covers("www.example.com"));
        assert!(!manifest.covers("notexample.com"));
        assert!(!manifest.covers("example.com.evil.test"));
        assert!(manifest.covers("MAIL.example.org"));
        assert!(manifest.covers_page("https://www.example.com:8443/inbox"));
        assert!(!manifest.covers_page("https://evil.test/?example.com"));
        assert!(!manifest.covers_page("https://example.com@evil.test/"));
        assert!(!manifest.covers_page("file://example.com/etc"));
    }

    #[test]
    fn bad_manifests_are_refused() {
        for bad in [
            r#"{"name": "Sample", "version": "1", "command": ["x"], "sites": ["a.test"]}"#,
            r#"{"name": "s", "version": "", "command": ["x"], "sites": ["a.test"]}"#,
            r#"{"name": "s", "version": "1", "command": [], "sites": ["a.test"]}"#,
            r#"{"name": "s", "version": "1", "command": ["x"], "sites": []}"#,
            r#"{"name": "s", "version": "1", "command": ["x"], "sites": ["https://a.test/"]}"#,
            "not json",
        ] {
            assert!(Manifest::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plugin_tools_are_named_by_their_plugin() {
        assert_eq!(
            split_tool("sample__read_heading"),
            Some(("sample", "read_heading"))
        );
        assert_eq!(split_tool("take_snapshot"), None);
        assert_eq!(split_tool("Bad__x"), None);
    }

    #[test]
    fn a_plugin_waits_for_the_person_and_again_when_its_manifest_changes() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("sample");
        std::fs::create_dir(&plugin).unwrap();
        std::fs::write(plugin.join(MANIFEST), SAMPLE).unwrap();
        let file = dir.path().join("plugins.json");
        let plugins = Plugins::load(Some(file.clone()));
        assert!(plugins.add(Path::new("relative")).is_err());
        assert_eq!(plugins.add(&plugin).unwrap(), "sample");
        assert!(plugins.add(&plugin).is_err(), "only once");
        assert_eq!(plugins.to_json()[0]["approved"], false);
        let seen: Value = serde_json::from_str(SAMPLE).unwrap();
        let other =
            json!({"name": "sample", "version": "9", "command": ["x"], "sites": ["a.test"]});
        assert!(
            !plugins.approve("sample", &other),
            "only what the person saw"
        );
        assert_eq!(plugins.to_json()[0]["approved"], false);
        assert!(plugins.approve("sample", &seen));
        assert_eq!(plugins.to_json()[0]["approved"], true);
        assert_eq!(plugins.to_json()[0]["on"], true);

        // Kept across restarts.
        let again = Plugins::load(Some(file.clone()));
        assert_eq!(again.to_json()[0]["approved"], true);

        // Someone changes how it starts: it waits for the person again.
        std::fs::write(
            plugin.join(MANIFEST),
            SAMPLE.replace("plugin.mjs", "other.mjs"),
        )
        .unwrap();
        let changed = Plugins::load(Some(file.clone()));
        assert_eq!(changed.to_json()[0]["approved"], false);
        assert_eq!(changed.to_json()[0]["changed"], true);

        changed.remove("sample");
        assert_eq!(Plugins::load(Some(file)).to_json(), json!([]));
    }
}
