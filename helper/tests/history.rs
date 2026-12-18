//! Cohelm keeps a history, on this computer only, of what each Agent did and
//! how the person answered each Pause. The person reads it in Cohelm and
//! can clear it (ADR 0011). Needs a Chromium build, as attach.rs does.

use std::time::Duration;

use cohelm_helper::{RunningHelper, start};
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};

mod common;
use common::{TEST_AGENT, args, call, connect_as, helper_config, start_site, test_chrome};

/// Run `script` in Cohelm's History page until it gives something other
/// than null.
async fn shown_in_history_page(helper: &RunningHelper, what: &str, script: &str) -> Value {
    let probe = helper.probe();
    let script = format!("(async () => {{ {script} }})()");
    for _ in 0..common::PAGE_TRIES {
        let shown = probe
            .run_in_cohelm_page("history.html", &script)
            .await
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        if !shown.is_null() {
            return shown;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the History page never showed {what}");
}

#[tokio::test]
async fn steps_and_pause_answers_are_kept_and_the_person_can_clear_them() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let site = start_site().await;
    let host = site.trim_start_matches("http://").to_owned();
    let profile = tempfile::tempdir().unwrap();
    let helper = start(helper_config(
        chrome,
        profile.path(),
        &format!("{site}/compose"),
    ))
    .await
    .expect("Helper starts");
    helper.agents().answer(TEST_AGENT, true);
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();

    // The person's tab may still be loading when the Helper is ready, and
    // a list then shows it without its address. Wait through the Helper's
    // own pipe, which the history doesn't keep.
    // The tab's target can carry the address while its document is still
    // the blank one it starts with, so ask the document itself.
    let mut last = Ok(None);
    for _ in 0..common::PAGE_TRIES {
        last = helper
            .probe()
            .run_in_page("/compose", "location.pathname === '/compose'")
            .await;
        if matches!(last, Ok(Some(Value::Bool(true)))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        matches!(last, Ok(Some(Value::Bool(true)))),
        "the compose tab never loaded: {last:?}"
    );

    // The Agent looks at the page, then tries to send, and the person
    // blocks it.
    let pages = call(&agent, "list_pages", json!({})).await;
    let id: u64 = pages
        .lines()
        .find(|l| l.contains("/compose"))
        .and_then(|l| l.split(':').next())
        .and_then(|id| id.trim().parse().ok())
        .unwrap_or_else(|| panic!("the compose tab in {pages}"));
    let seen = call(&agent, "take_snapshot", json!({ "pageId": id })).await;
    let send = seen
        .lines()
        .find(|l| l.contains("\"Send message\""))
        .and_then(|l| l.trim_start().strip_prefix("uid="))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("Send message in {seen}"))
        .to_owned();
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
    let mut changed = helper.pauses().watch();
    let pause = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(waiting) = helper.pauses().waiting().first() {
                return waiting.id;
            }
            changed.changed().await.unwrap();
        }
    })
    .await
    .expect("a Pause waits for the person");
    helper.pauses().answer(pause, false);
    held.await.unwrap();

    // The history holds each step with its Agent, site and place, and the
    // Pause with how the person answered.
    let entries = helper.history().entries();
    let tools: Vec<&str> = entries
        .iter()
        .filter(|e| e["kind"] == "action")
        .filter_map(|e| e["tool"].as_str())
        .collect();
    assert_eq!(
        tools,
        ["list_pages", "take_snapshot", "click"],
        "{entries:?}"
    );
    let snapshot = &entries[1];
    assert_eq!(snapshot["agent"], TEST_AGENT);
    assert_eq!(snapshot["site"], json!(host));
    assert_eq!(snapshot["place"], "tab");
    assert_eq!(snapshot["outcome"], "done");
    assert!(snapshot["at"].as_u64().unwrap() > 0);
    let pause = entries
        .iter()
        .find(|e| e["kind"] == "pause")
        .expect("the Pause is kept");
    assert_eq!(pause["answer"], "blocked");
    assert_eq!(pause["site"], json!(host));
    assert!(
        pause["step"].as_str().unwrap().contains("Send message"),
        "{pause}"
    );
    let click = entries.last().unwrap();
    assert_eq!(click["tool"], "click");
    assert_eq!(click["outcome"], "blocked");
    // Nothing the Agent saw or typed is kept, and no full addresses.
    let kept = serde_json::to_string(&entries).unwrap();
    assert!(!kept.contains("/compose"), "{kept}");

    // The person reads it in Cohelm, newest first.
    helper
        .probe()
        .open_cohelm_page("history.html")
        .await
        .unwrap();
    let shown = shown_in_history_page(
        &helper,
        "the steps",
        "const rows = [...document.querySelectorAll('#entries .entry')]; \
         return rows.length >= 4 ? rows.map(r => r.dataset.kind) : null;",
    )
    .await;
    assert_eq!(shown[0], "action", "the blocked click is newest");
    assert!(shown.as_array().unwrap().contains(&json!("pause")));

    // And clears it, after saying yes once more.
    shown_in_history_page(
        &helper,
        "the clear button",
        "document.getElementById('clear').click(); \
         document.getElementById('confirm').click(); return true;",
    )
    .await;
    shown_in_history_page(
        &helper,
        "an empty history",
        "return document.querySelectorAll('#entries .entry').length === 0 \
           && !document.getElementById('empty').hidden ? true : null;",
    )
    .await;
    assert!(helper.history().entries().is_empty());
    let file = profile.path().join("Cohelm History.jsonl");
    assert_eq!(std::fs::read_to_string(file).unwrap_or_default(), "");

    // The person takes the History tab to a website: the site gets
    // nothing, and can't clear the history.
    shown_in_history_page(
        &helper,
        "the way out",
        &format!("location.href = '{site}/sign-in?left-cohelm'; return true;"),
    )
    .await;
    let probe = helper.probe();
    let mut listening = false;
    for _ in 0..100 {
        let set = probe
            .run_in_page(
                "left-cohelm",
                "(() => { globalThis.got = []; \
                 globalThis.cohelmReceive = (s) => globalThis.got.push(s); return true; })()",
            )
            .await
            .ok()
            .flatten();
        if set.is_some() {
            listening = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(listening, "the site loaded in the History tab");
    call(&agent, "list_pages", json!({})).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let got = probe
        .run_in_page("left-cohelm", "globalThis.got.length")
        .await
        .unwrap();
    assert_eq!(got, Some(json!(0)), "the site got Cohelm's lists");
    probe
        .run_in_page(
            "left-cohelm",
            "globalThis.cohelmSend && globalThis.cohelmSend('{\"clearHistory\":true}'), true",
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        !helper.history().entries().is_empty(),
        "the site cleared the history"
    );

    agent.cancel().await.unwrap();
    helper.stop().await;
}
