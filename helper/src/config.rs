use std::{net::SocketAddr, path::PathBuf, time::Duration};

use crate::{
    backend::DevtoolsCommand, background::AgentMode, browser::BrowserCommand, tabs::TabPolicy,
    updates::UpdateCheck,
};

/// How the Helper is started.
#[derive(Debug, Clone)]
pub struct HelperConfig {
    /// Where Agents connect. Must be a loopback address.
    pub listen: SocketAddr,
    /// How to start the person's Cohelm browser, which the Helper drives
    /// over a private pipe.
    pub browser: BrowserCommand,
    /// How to start Chrome DevTools MCP.
    pub devtools: DevtoolsCommand,
    /// Where the Agents the person allowed are kept. By default a file in
    /// the browser profile, so they go with it.
    pub agents_file: Option<PathBuf>,
    /// Where the history of Agent steps and Pauses is kept, on this
    /// computer only. By default a file in the browser profile.
    pub history_file: Option<PathBuf>,
    /// How long a new Agent's call is held while the person decides.
    pub approval_wait: Duration,
    /// How long a Pause waits for the person before it counts as blocked.
    pub pause_wait: Duration,
    /// How the Helper looks for a newer Cohelm. None never looks.
    pub updates: Option<UpdateCheck>,
    /// Which of the person's tabs Agents may work in.
    pub tabs: TabPolicy,
    /// Where an Agent works until the person picks a default in the Setup
    /// wizard, or a place for that Agent in the Agents list: on screen or
    /// in a Background window.
    pub agent_mode: AgentMode,
    /// Where the person's own settings are kept, such as their default. By
    /// default a file in the browser profile.
    pub settings_file: Option<PathBuf>,
    /// Open the Setup wizard the first time Cohelm runs with this profile.
    pub open_setup: bool,
    /// Where the local plugins the person added are kept, with their
    /// answers. By default a file in the browser profile.
    pub plugins_file: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum HelperError {
    #[error("the Helper only listens on this computer, not on {0}")]
    NotLoopback(SocketAddr),
    #[error("the browser profile folder must be a full path, not {0}")]
    Profile(PathBuf),
    #[error("no extension manifest.json in {0}")]
    Extension(PathBuf),
    #[error("could not start the browser {0}: {1}")]
    BrowserStart(String, String),
    #[error("could not start Chrome DevTools MCP: {0}")]
    Devtools(String),
    #[error("can't reach the browser: {0}")]
    BrowserUnreachable(String),
    #[error("lost the connection to Chrome DevTools MCP")]
    DevtoolsClosed,
    #[error("Cohelm is already running: {0} is in use")]
    AlreadyRunning(SocketAddr),
    #[error("the browser closed")]
    BrowserClosed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl HelperConfig {
    pub fn new(listen: SocketAddr, browser: BrowserCommand) -> Self {
        Self {
            listen,
            agents_file: Some(browser.profile_dir.join("Cohelm Agents.json")),
            history_file: Some(browser.profile_dir.join("Cohelm History.jsonl")),
            settings_file: Some(browser.profile_dir.join("Cohelm Settings.json")),
            open_setup: true,
            plugins_file: Some(browser.profile_dir.join("Cohelm Plugins.json")),
            browser,
            devtools: DevtoolsCommand::default(),
            approval_wait: Duration::from_secs(60),
            pause_wait: crate::pauses::PAUSE_WAIT,
            updates: None,
            tabs: TabPolicy::default(),
            agent_mode: AgentMode::default(),
        }
    }

    /// Refuse anything that would let another machine drive the browser.
    pub fn validate(&self) -> Result<(), HelperError> {
        if !self.listen.ip().is_loopback() {
            return Err(HelperError::NotLoopback(self.listen));
        }
        self.browser.validate()
    }
}
