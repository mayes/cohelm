//! The person's tabs stay theirs until they share one. Agents see only the
//! tabs they share and the tabs Agents open themselves; the person can take
//! over a shared tab, and Agents wait until they hand it back (ADR 0009).
//!
//! The person acts from Cohelm's toolbar button; these tests act through the
//! Helper's own hook, at the same seam. Needs a Chromium build, as attach.rs
//! does.

use std::time::Duration;

use cohelm_helper::{BrowserProbe, RunningHelper, TabAct, TabPolicy, TabState, start};
use serde_json::{Value, json};

mod common;
use common::{
    Agent, EXTENSION_PAGE, TEST_AGENT, call, connect_as, helper_config, start_site, test_chrome,
};

/// The page target whose address contains `part`, once the browser has it.
async fn page_of(probe: &BrowserProbe, part: &str) -> String {
    for _ in 0..100 {
        if let Some(page) = probe.page_target(part).await.unwrap() {
            return page;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no page at {part}");
}

/// Call list_pages until `done` holds for what it shows. Gives that last
/// listing and every listing on the way, since Cohelm tells the Agent what
/// happened once, on its next call, which may come a moment before Chrome
/// DevTools MCP has caught up with the change.
async fn listing_until(agent: &Agent, what: &str, done: impl Fn(&str) -> bool) -> (String, String) {
    let mut shown = String::new();
    let mut all = String::new();
    for _ in 0..50 {
        shown = call(agent, "list_pages", json!({})).await;
        all.push_str(&shown);
        if done(&shown) {
            return (shown, all);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("list_pages never showed {what}:\n{shown}");
}

/// The pageId the Agent's page list gives the tab at `url`. Cohelm's notes
/// to the Agent can name the tab too, so only a page line counts.
async fn page_id_listed(agent: &Agent, url: &str) -> u64 {
    let mut shown = String::new();
    for _ in 0..50 {
        shown = call(agent, "list_pages", json!({})).await;
        let id = shown.lines().find_map(|l| {
            let (id, rest) = l.trim_start().split_once(": ")?;
            rest.contains(url).then(|| id.parse().ok()).flatten()
        });
        if let Some(id) = id {
            return id;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("list_pages never gave {url} a pageId:\n{shown}");
}

/// Wait until `check` holds.
async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..100 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never: {what}");
}

/// Run `script` in Cohelm's Agents page, where the person's own controls
/// live, with `page` bound to the page target the test is about.
async fn in_agents_page(probe: &BrowserProbe, page: &str, script: &str) -> Value {
    let script = format!(
        "(async () => {{ const page = {page:?}; \
         const tabOf = async () => (await chrome.debugger.getTargets()) \
           .find((t) => t.type === 'page' && t.id === page)?.tabId; \
         {script} }})()"
    );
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

/// The toolbar mark on the tab `page` is in.
async fn mark_on(probe: &BrowserProbe, page: &str) -> Value {
    in_agents_page(
        probe,
        page,
        "const tabId = await tabOf(); \
         return tabId === undefined ? null : chrome.action.getBadgeText({ tabId });",
    )
    .await
}

async fn mark_becomes(probe: &BrowserProbe, page: &str, want: &str) {
    let mut last = Value::Null;
    for _ in 0..100 {
        last = mark_on(probe, page).await;
        if last == json!(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the toolbar mark never became {want:?}: {last}");
}

async fn chosen_tabs_helper(
    chrome: std::path::PathBuf,
    profile: &std::path::Path,
    first: &str,
) -> RunningHelper {
    let mut config = helper_config(chrome, profile, first);
    config.tabs = TabPolicy::Chosen;
    let helper = start(config).await.expect("Helper starts");
    helper.agents().answer(TEST_AGENT, true);
    helper
}

#[tokio::test]
async fn agents_see_only_the_tabs_the_person_shares_until_they_take_over() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let helper = chosen_tabs_helper(chrome, profile.path(), &format!("{site}/sign-in")).await;
    let probe = helper.probe();
    let page = page_of(&probe, "/sign-in").await;
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();

    // The person's tab is theirs: the Agent doesn't see it, and hears that
    // there are tabs it can ask for.
    let shown = call(&agent, "list_pages", json!({})).await;
    assert!(!shown.contains("/sign-in"), "{shown}");
    assert!(shown.contains("aren't shared with you"), "{shown}");
    assert_eq!(helper.tab_state(&page), TabState::Private);

    // The person shares it: the Agent sees it and works there.
    helper.act_on_tab(TabAct::Share, &page).await.unwrap();
    assert_eq!(helper.tab_state(&page), TabState::Shared);
    let (shown, _) = listing_until(&agent, "the shared tab", |s| s.contains("/sign-in")).await;
    assert!(!shown.contains("aren't shared with you"), "{shown}");
    until("the Agent works in the shared tab", || {
        helper.agent_working_in(&page)
    })
    .await;
    probe.open_cohelm_page("agents.html").await.unwrap();
    mark_becomes(&probe, &page, "AI").await;

    // The mark stays on as the Agent takes the tab to another page, though
    // Chrome clears a tab's own mark on each page it loads.
    let page_id = page_id_listed(&agent, "/sign-in").await;
    call(
        &agent,
        "navigate_page",
        json!({ "pageId": page_id, "type": "url", "url": format!("{site}/sign-in?again") }),
    )
    .await;
    mark_becomes(&probe, &page, "AI").await;

    // The person takes over: the tab leaves the Agent's list, the Agent hears
    // why, and the mark clears.
    helper.act_on_tab(TabAct::TakeOver, &page).await.unwrap();
    assert_eq!(helper.tab_state(&page), TabState::TakenOver);
    let (_, said) = listing_until(&agent, "the tab gone", |s| !s.contains("/sign-in")).await;
    assert!(said.contains("took over the tab"), "{said}");
    assert!(!helper.agent_working_in(&page));
    mark_becomes(&probe, &page, "").await;

    // While it's theirs, the person moves on in the tab.
    let moved = in_agents_page(
        &probe,
        &page,
        &format!(
            "await chrome.tabs.update(await tabOf(), {{ url: {:?} }}); return true;",
            format!("{site}/account")
        ),
    )
    .await;
    assert_eq!(moved, json!(true));
    let page = page_of(&probe, "/account").await;

    // They hand it back as it now stands.
    helper.act_on_tab(TabAct::HandBack, &page).await.unwrap();
    assert_eq!(helper.tab_state(&page), TabState::Shared);
    let (_, said) = listing_until(&agent, "the tab handed back", |s| s.contains("/account")).await;
    assert!(said.contains("handed back"), "{said}");

    // Then they stop sharing it, and it's private again.
    helper.act_on_tab(TabAct::Unshare, &page).await.unwrap();
    assert_eq!(helper.tab_state(&page), TabState::Private);
    let (_, said) = listing_until(&agent, "the tab unshared", |s| !s.contains("/account")).await;
    assert!(said.contains("stopped sharing"), "{said}");

    agent.cancel().await.unwrap();
    helper.stop().await;
}

#[tokio::test]
async fn an_agents_own_tabs_are_shared_with_it() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let helper = chosen_tabs_helper(chrome, profile.path(), &format!("{site}/sign-in")).await;
    let probe = helper.probe();
    page_of(&probe, "/sign-in").await;
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();

    let opened = call(
        &agent,
        "new_page",
        json!({ "url": format!("{site}/account") }),
    )
    .await;
    assert!(opened.contains("/account"), "{opened}");
    assert!(
        !opened.contains("/sign-in"),
        "the person's tab stays private: {opened}"
    );
    let page = page_of(&probe, "/account").await;
    assert_eq!(helper.tab_state(&page), TabState::Shared);
    until("the Agent works in its own tab", || {
        helper.agent_working_in(&page)
    })
    .await;

    // Cohelm's own pages, such as this one, are never the Agent's.
    probe.open_cohelm_page("agents.html").await.unwrap();
    let shown = call(&agent, "list_pages", json!({})).await;
    assert!(!shown.contains(EXTENSION_PAGE), "{shown}");

    agent.cancel().await.unwrap();
    helper.stop().await;
}
