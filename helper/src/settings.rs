//! The person's own Cohelm settings, kept beside the browser profile: where
//! Agents work until the person picks for each one, and whether the Setup
//! wizard has been shown.

use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};

use serde_json::{Value, json};
use tokio::sync::watch;

use crate::background::AgentMode;

pub(crate) struct Settings {
    file: Option<PathBuf>,
    state: Mutex<State>,
    /// Where Agents work when the person hasn't picked a default yet.
    fallback: AgentMode,
    changed: watch::Sender<()>,
    /// Held while the file is written, so the newest settings are written
    /// last.
    saving: Mutex<()>,
}

#[derive(Default)]
struct State {
    agent_mode: Option<AgentMode>,
    setup_shown: bool,
}

impl Settings {
    /// The settings kept in `file`, or in memory only with None.
    pub(crate) fn load(file: Option<PathBuf>, fallback: AgentMode) -> Self {
        let text = file
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok());
        let saved = text
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        // A file that's there but can't be read isn't a first run: the
        // wizard has opened before.
        let unreadable = text.is_some() && saved.is_none();
        if unreadable && let Some(path) = &file {
            tracing::warn!(
                "couldn't read Cohelm's settings in {}; starting from the defaults",
                path.display()
            );
        }
        let saved = saved.unwrap_or_default();
        Self {
            file,
            state: Mutex::new(State {
                agent_mode: saved["agentMode"].as_str().and_then(|m| m.parse().ok()),
                setup_shown: saved["setupShown"] == true || unreadable,
            }),
            fallback,
            changed: watch::channel(()).0,
            saving: Mutex::new(()),
        }
    }

    pub(crate) fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where an Agent works until the person picks for it.
    pub(crate) fn agent_mode(&self) -> AgentMode {
        self.lock().agent_mode.unwrap_or(self.fallback)
    }

    /// Whether the person has picked where Agents work by default.
    pub(crate) fn agent_mode_picked(&self) -> bool {
        self.lock().agent_mode.is_some()
    }

    /// The person picked where Agents work by default.
    pub(crate) fn set_agent_mode(&self, mode: AgentMode) {
        self.lock().agent_mode = Some(mode);
        tracing::info!("Agents work {} by default now", mode.name());
        self.save();
        self.changed.send_replace(());
    }

    /// Whether the Setup wizard has opened on its own before.
    pub(crate) fn setup_shown(&self) -> bool {
        self.lock().setup_shown
    }

    /// The Setup wizard opened on its own: it doesn't again.
    pub(crate) fn mark_setup_shown(&self) {
        if !std::mem::replace(&mut self.lock().setup_shown, true) {
            self.save();
        }
    }

    /// Write the settings through a new file, so a crash never leaves half
    /// of one.
    fn save(&self) {
        let Some(path) = &self.file else {
            return;
        };
        let _saving = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        let text = {
            let state = self.lock();
            json!({
                "agentMode": state.agent_mode.map(AgentMode::name),
                "setupShown": state.setup_shown,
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
            tracing::warn!("couldn't save Cohelm's settings to {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_persons_default_and_the_first_run_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let settings = Settings::load(Some(file.clone()), AgentMode::OnScreen);
        assert_eq!(settings.agent_mode(), AgentMode::OnScreen, "the fallback");
        assert!(!settings.setup_shown());
        settings.mark_setup_shown();
        assert!(settings.setup_shown());
        settings.set_agent_mode(AgentMode::Background);

        let again = Settings::load(Some(file), AgentMode::OnScreen);
        assert_eq!(again.agent_mode(), AgentMode::Background);
        assert!(again.setup_shown(), "not after a restart either");
    }

    #[test]
    fn only_a_missing_file_is_a_first_run() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let missing = Settings::load(Some(file.clone()), AgentMode::Background);
        assert_eq!(missing.agent_mode(), AgentMode::Background);
        assert!(!missing.agent_mode_picked());
        assert!(!missing.setup_shown(), "a first run");
        std::fs::write(&file, "{ not json").unwrap();
        let broken = Settings::load(Some(file), AgentMode::Background);
        assert_eq!(broken.agent_mode(), AgentMode::Background);
        assert!(
            broken.setup_shown(),
            "not a first run: the wizard opened before"
        );
    }
}
