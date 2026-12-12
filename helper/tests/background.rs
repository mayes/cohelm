//! An Agent can work in a Background window: a window of its own, on the
//! person's sessions, that stays minimized until the person brings it up. A
//! Pause there raises a notification and waits, and the window closes when
//! its Agent goes (ADR 0010).
//!
//! The person acts from Cohelm's Agents list; these tests act there too, or
//! through the Helper's own hooks at the same seam. Needs a Chromium build,
//! as attach.rs does.

use std::time::Duration;

use cohelm_helper::{AgentMode, BrowserProbe, RunningHelper, TabAct, TabState, start};
use serde_json::{Value, json};

mod common;
use common::{
    Agent, TEST_AGENT, args, call, connect_as, helper_config, start_site, test_chrome, text_of,
};
use rmcp::model::CallToolRequestParams;

/// The page target whose address contains `part`, once the browser has it.
/// Wait until the person's sign-in page has loaded, so its cookie is set
/// before an Agent opens a page that needs it.
async fn signed_in(probe: &BrowserProbe) {
    for _ in 0..100 {
        let shown = probe
            .run_in_page(
                "/sign-in",
                "document.body?.textContent.includes('Welcome back') ?? false",
            )
            .await
            .unwrap();
        if shown == Some(json!(true)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the person's sign-in page never loaded");
}

async fn page_of(probe: &BrowserProbe, part: &str) -> String {
    for _ in 0..100 {
        if let Some(page) = probe.page_target(part).await.unwrap() {
            return page;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no page at {part}");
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

/// Run `script` in Cohelm's Agents page, where the person's own controls
/// live.
async fn in_agents_page(probe: &BrowserProbe, script: &str) -> Value {
    let script = format!("(async () => {{ {script} }})()");
    for _ in 0..common::PAGE_TRIES {
        if let Some(value) = probe
            .run_in_cohelm_page("agents.html", &script)
            .await
            .unwrap()
        {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Cohelm's Agents page never opened");
}

/// Run `script` in the Agents page until it gives something other than
/// null.
async fn shown_in_agents_page(probe: &BrowserProbe, what: &str, script: &str) -> Value {
    for _ in 0..100 {
        let shown = in_agents_page(probe, script).await;
        if !shown.is_null() {
            return shown;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the Agents page never showed {what}");
}

/// A Helper whose Agents work in the background until the person picks
/// otherwise, open on the page where the person signs in.
async fn background_helper(profile: &std::path::Path, site: &str) -> RunningHelper {
    let chrome = test_chrome().expect("checked by the caller");
    let mut config = helper_config(chrome, profile, &format!("{site}/sign-in"));
    config.agent_mode = AgentMode::Background;
    config.pause_wait = Duration::from_secs(30);
    let helper = start(config).await.expect("Helper starts");
    helper.agents().answer(TEST_AGENT, true);
    helper
}

/// The Agent's id for the page at `part`, from list_pages.
async fn page_id(agent: &Agent, part: &str) -> u64 {
    let shown = call(agent, "list_pages", json!({})).await;
    shown
        .lines()
        .find(|l| l.contains(part))
        .and_then(|l| l.split(':').next())
        .and_then(|id| id.trim().parse().ok())
        .unwrap_or_else(|| panic!("{part} in {shown}"))
}

#[tokio::test]
async fn an_agent_in_the_background_works_in_its_own_window_on_the_persons_sessions() {
    if test_chrome().is_none() {
        return;
    }
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let helper = background_helper(profile.path(), &site).await;
    let probe = helper.probe();
    let persons = page_of(&probe, "/sign-in").await;
    signed_in(&probe).await;
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();

    // The Agent's page opens in a window of its own, minimized, and is
    // signed in with the person's session.
    call(
        &agent,
        "new_page",
        json!({ "url": format!("{site}/account") }),
    )
    .await;
    let page = page_of(&probe, "/account").await;
    let (window, state) = probe.window_of(&page).await.unwrap();
    assert_ne!(window, probe.window_of(&persons).await.unwrap().0);
    assert_eq!(state, "minimized");
    let id = page_id(&agent, "/account").await;
    let seen = call(&agent, "take_snapshot", json!({ "pageId": id })).await;
    assert!(seen.contains("Signed in as Ada"), "{seen}");

    // The person sees it in the Agents list, with its Agent and what it's
    // doing, and their default for the Agent.
    let listed = helper.background_windows();
    assert_eq!(listed[0]["page"], json!(page), "{listed}");
    assert_eq!(listed[0]["agent"], json!(TEST_AGENT), "{listed}");
    assert_eq!(listed[0]["doing"], json!("take snapshot"), "{listed}");
    probe.open_cohelm_page("agents.html").await.unwrap();
    let row = shown_in_agents_page(
        &probe,
        "the Background window",
        &format!(
            "const row = document.querySelector('#windows [data-page=\"{page}\"]'); \
             const mode = document.querySelector('#allowed select.mode'); \
             return row && mode ? row.textContent + ' | ' + mode.value : null;"
        ),
    )
    .await;
    assert!(row.as_str().unwrap().contains(TEST_AGENT), "{row}");
    assert!(row.as_str().unwrap().ends_with("| background"), "{row}");

    // They bring it up from there, and can take over as in any tab.
    in_agents_page(
        &probe,
        &format!(
            "document.querySelector('#windows [data-page=\"{page}\"] button').click(); return true;"
        ),
    )
    .await;
    until("the window is up", async || {
        probe.window_of(&page).await.unwrap().1 == "normal"
    })
    .await;
    helper.act_on_tab(TabAct::TakeOver, &page).await.unwrap();
    assert_eq!(helper.tab_state(&page), TabState::TakenOver);
    let page = page_of(&probe, "/account").await;
    helper.act_on_tab(TabAct::HandBack, &page).await.unwrap();
    assert_eq!(helper.tab_state(&page), TabState::Shared);

    // The person switches the Agent to on screen: its next page opens in a
    // tab, not a Background window.
    in_agents_page(
        &probe,
        "const mode = document.querySelector('#allowed select.mode'); \
         mode.value = 'onScreen'; mode.dispatchEvent(new Event('change')); return true;",
    )
    .await;
    until("the pick is kept", async || {
        helper.agents().mode_picked(TEST_AGENT) == Some(AgentMode::OnScreen)
    })
    .await;
    call(
        &agent,
        "new_page",
        json!({ "url": format!("{site}/whoami") }),
    )
    .await;
    let on_screen = page_of(&probe, "/whoami").await;
    assert_ne!(probe.window_of(&on_screen).await.unwrap().1, "minimized");
    let listed = helper.background_windows();
    assert!(!listed.to_string().contains(&on_screen), "{listed}");

    // Disconnecting the Agent closes its Background window, and only that.
    helper.disconnect(TEST_AGENT).await;
    until("the Background window closes", async || {
        probe.page_target("/account").await.unwrap().is_none()
    })
    .await;
    assert!(probe.page_target("/sign-in").await.unwrap().is_some());
    assert_eq!(helper.background_windows(), json!([]));

    helper.stop().await;
}

#[tokio::test]
async fn a_pause_in_a_background_window_raises_a_notification_and_waits() {
    if test_chrome().is_none() {
        return;
    }
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let helper = background_helper(profile.path(), &site).await;
    let probe = helper.probe();
    page_of(&probe, "/sign-in").await;
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();
    call(
        &agent,
        "new_page",
        json!({ "url": format!("{site}/compose") }),
    )
    .await;
    page_of(&probe, "/compose").await;
    let id = page_id(&agent, "/compose").await;
    let seen = call(&agent, "take_snapshot", json!({ "pageId": id })).await;
    let send = seen
        .lines()
        .find(|l| l.contains("\"Send message\""))
        .and_then(|l| l.trim_start().strip_prefix("uid="))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("Send message in {seen}"))
        .to_owned();

    // The risky step waits at a Pause, which waits minimized behind a
    // notification rather than jumping onto the screen.
    let held = tokio::spawn({
        let agent = agent.peer().clone();
        async move {
            agent
                .call_tool(
                    CallToolRequestParams::new("click")
                        .with_arguments(args(json!({ "pageId": id, "uid": send }))),
                )
                .await
                .unwrap()
        }
    });
    let pause = loop {
        if let Some(pause) = probe.page_target("pause.html").await.unwrap() {
            break pause;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(probe.window_of(&pause).await.unwrap().1, "minimized");
    probe.open_cohelm_page("agents.html").await.unwrap();
    let notified = shown_in_agents_page(
        &probe,
        "the notification",
        &format!(
            "const all = await chrome.notifications.getAll(); \
             return all['pause:{pause}'] ? Object.keys(all) : null;"
        ),
    )
    .await;
    assert_eq!(notified, json!([format!("pause:{pause}")]));
    assert!(!held.is_finished(), "the step waits for the person");

    // The person answers, and the notification goes with the Pause.
    let waiting = helper.pauses().waiting()[0].id;
    helper.pauses().answer(waiting, true);
    let done = tokio::time::timeout(Duration::from_secs(10), held)
        .await
        .expect("the step goes ahead once allowed")
        .unwrap();
    assert_ne!(done.is_error, Some(true), "{}", text_of(&done));
    shown_in_agents_page(
        &probe,
        "the notification gone",
        "const all = await chrome.notifications.getAll(); \
         return Object.keys(all).length === 0 ? true : null;",
    )
    .await;

    // When the Agent finishes, its Background window closes.
    agent.cancel().await.unwrap();
    for _ in 0..200 {
        if probe.page_target("/compose").await.unwrap().is_none() {
            helper.stop().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the Background window stayed open after its Agent finished");
}
