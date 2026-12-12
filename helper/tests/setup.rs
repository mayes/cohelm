//! The Setup wizard opens the first time Cohelm runs, walks the person
//! through getting ready, and opens again from the Agents list (ADR 0012).
//! Needs a Chromium build, as attach.rs does.

use std::time::Duration;

use cohelm_helper::{AgentMode, BrowserProbe, RunningHelper, start};
use serde_json::{Value, json};

mod common;
use common::{TEST_AGENT, call, connect_as, helper_config, start_site, test_chrome};

/// A Helper on `profile` that opens the wizard on its first run, as Cohelm
/// does.
async fn first_run_helper(profile: &std::path::Path, site: &str) -> RunningHelper {
    let chrome = test_chrome().expect("checked by the caller");
    let mut config = helper_config(chrome, profile, &format!("{site}/sign-in"));
    config.open_setup = true;
    start(config).await.expect("Helper starts")
}

/// Wait until `check` holds.
async fn until(what: &str, check: impl AsyncFn() -> bool) {
    for _ in 0..100 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

/// Run `script` in the Setup wizard until it gives something other than
/// null.
async fn in_wizard(probe: &BrowserProbe, what: &str, script: &str) -> Value {
    let script =
        format!("(async () => {{ const $ = (id) => document.getElementById(id); {script} }})()");
    for _ in 0..common::PAGE_TRIES {
        let shown = probe
            .run_in_cohelm_page("setup.html", &script)
            .await
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        if !shown.is_null() {
            return shown;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the Setup wizard never showed {what}");
}

/// Press Next or Skip, then give the step it shows.
async fn press(probe: &BrowserProbe, button: &str) -> Value {
    in_wizard(
        probe,
        button,
        &format!("$('{button}').click(); return document.body.dataset.step;"),
    )
    .await
}

#[tokio::test]
async fn the_wizard_opens_once_and_gets_the_person_ready() {
    if test_chrome().is_none() {
        return;
    }
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let helper = first_run_helper(profile.path(), &site).await;
    let probe = helper.probe();

    // It opens on its own, on the first step.
    let step = in_wizard(
        &probe,
        "its first step",
        "return document.body.dataset.step;",
    )
    .await;
    assert_eq!(step, "import");

    // The imports are the browser's own.
    in_wizard(
        &probe,
        "the import button",
        "$('import-bookmarks').click(); return true;",
    )
    .await;
    until("the browser's import page opens", async || {
        probe
            .page_target("chrome://settings/importData")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // An Agent can't work in the browser's own page, though the person
    // opened it in a tab: it isn't listed, and if it were, every step on it
    // is refused.
    helper.agents().answer(TEST_AGENT, true);
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();
    let pages = call(&agent, "list_pages", json!({})).await;
    let import: Option<u64> = pages
        .lines()
        .find(|l| l.contains("chrome://settings/importData"))
        .and_then(|l| l.split(':').next())
        .and_then(|id| id.trim().parse().ok());
    for (tool, arguments) in import.into_iter().flat_map(|import| {
        [
            ("select_page", json!({ "pageId": import })),
            ("take_snapshot", json!({ "pageId": import })),
        ]
    }) {
        let result = agent
            .call_tool(
                rmcp::model::CallToolRequestParams::new(tool)
                    .with_arguments(common::args(arguments)),
            )
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true), "{tool} on the import page");
    }
    agent.cancel().await.unwrap();

    // The person adds the sites they'll share and opens them to sign in.
    assert_eq!(press(&probe, "next").await, "sign-in");
    let refused = in_wizard(
        &probe,
        "a refused address",
        "$('site').value = 'javascript:alert(1)'; $('add-site').requestSubmit(); \
         return [$('site-error').textContent, $('sites').children.length];",
    )
    .await;
    assert_ne!(refused[0], "", "{refused}");
    assert_eq!(refused[1], 0, "{refused}");
    let refused = in_wizard(
        &probe,
        "a refused address",
        "$('site').value = 'https://ada:secret@mail.example.com'; \
         $('add-site').requestSubmit(); \
         return [$('site-error').textContent, $('sites').children.length];",
    )
    .await;
    assert_ne!(refused[0], "", "{refused}");
    assert_eq!(refused[1], 0, "{refused}");
    in_wizard(
        &probe,
        "the added site",
        &format!(
            "$('site').value = '{site}/sign-in?from-setup'; $('add-site').requestSubmit(); \
             $('open-sites').click(); return $('sites').children.length;"
        ),
    )
    .await;
    until("the site opens", async || {
        probe.page_target("from-setup").await.unwrap().is_some()
    })
    .await;

    // Their default is the setting Background windows use.
    assert_eq!(press(&probe, "next").await, "mode");
    assert_eq!(helper.default_agent_mode(), AgentMode::OnScreen);
    let ticked = in_wizard(
        &probe,
        "the choices",
        "return document.querySelectorAll('input[name=mode]:checked').length;",
    )
    .await;
    assert_eq!(ticked, 0, "nothing is picked until the person picks");
    in_wizard(
        &probe,
        "the background choice",
        "document.querySelector('input[value=background]').click(); return true;",
    )
    .await;
    until("the default is kept", async || {
        helper.default_agent_mode() == AgentMode::Background
    })
    .await;

    // The connect step shows the details and says when the first Agent is in.
    assert_eq!(press(&probe, "next").await, "connect");
    let shown = in_wizard(
        &probe,
        "the address",
        "return $('url').textContent || null;",
    )
    .await;
    assert_eq!(shown, json!(helper.mcp_url));
    // Allowed earlier isn't connected now.
    in_wizard(
        &probe,
        "no Agent yet",
        "return $('agent-status').textContent.includes('Waiting') || null;",
    )
    .await;
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();
    call(&agent, "list_pages", json!({})).await;
    in_wizard(
        &probe,
        "the first Agent",
        &format!(
            "return $('agent-status').textContent.includes('{TEST_AGENT} is connected') || null;"
        ),
    )
    .await;

    // The Pause explainer names the steps that stop.
    assert_eq!(press(&probe, "next").await, "pause");
    let explained = in_wizard(
        &probe,
        "the explainer",
        "return document.querySelector('section[data-step=pause]').textContent;",
    )
    .await;
    for word in ["sends", "pays", "submits", "deletes"] {
        assert!(explained.as_str().unwrap().contains(word), "{explained}");
    }
    press(&probe, "next").await;
    until("the wizard closes when done", async || {
        probe.page_target("setup.html").await.unwrap().is_none()
    })
    .await;
    agent.cancel().await.unwrap();
    helper.stop().await;

    // Not on its own again, but from the Agents list, where it can be
    // skipped step by step or all at once.
    let helper = first_run_helper(profile.path(), &site).await;
    let probe = helper.probe();
    assert_eq!(helper.default_agent_mode(), AgentMode::Background);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(probe.page_target("setup.html").await.unwrap().is_none());
    probe.open_cohelm_page("agents.html").await.unwrap();
    let mut clicked = false;
    for _ in 0..common::PAGE_TRIES {
        clicked = probe
            .run_in_cohelm_page(
                "agents.html",
                "document.getElementById('setup').click(), true",
            )
            .await
            .ok()
            .flatten()
            .is_some();
        if clicked {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(clicked, "Set up in the Agents list");
    assert_eq!(press(&probe, "skip").await, "sign-in");
    assert_eq!(press(&probe, "skip").await, "mode");
    let ticked = in_wizard(
        &probe,
        "the person's pick",
        "return document.querySelector('input[name=mode]:checked')?.value ?? null;",
    )
    .await;
    assert_eq!(ticked, "background");
    assert_eq!(press(&probe, "back").await, "sign-in");
    in_wizard(&probe, "skip setup", "$('skip-all').click(); return true;").await;
    until("the wizard closes when skipped", async || {
        probe.page_target("setup.html").await.unwrap().is_none()
    })
    .await;
    helper.stop().await;
}
