//! Smoke test of an installed Cohelm: the person starts the app, the Helper
//! starts the bundled browser with the built-in extension, and an Agent works
//! in the person's tab through the bundled Chrome DevTools MCP, a risky
//! step waits at a Pause, and the History records both.
//!
//! Set COHELM_PACKAGED_HELPER to the installed Helper: on a Mac
//! `Cohelm.app/Contents/MacOS/Cohelm`, on Windows the installed `Cohelm.exe`.
//! The test runs it as installed, with nothing pointing it at other parts.
//! Skipped when the variable isn't set.

use std::{path::PathBuf, process::Stdio, time::Duration};

use rmcp::model::CallToolRequestParams;
use serde_json::json;

mod common;
use common::{Agent, TEST_AGENT, args, call, connect_as, start_site, text_of};

#[tokio::test]
async fn installed_cohelm_starts_its_browser_and_serves_an_agent() {
    let Some(helper_exe) = std::env::var_os("COHELM_PACKAGED_HELPER").map(PathBuf::from) else {
        eprintln!("skipped: set COHELM_PACKAGED_HELPER to an installed Cohelm Helper");
        return;
    };
    let site = start_site().await;
    let home = tempfile::tempdir().unwrap();
    let profile = home.path().join("User Data");
    let addr = {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap()
    };
    // The person allowed the test's Agent before, as Cohelm keeps it.
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(
        profile.join("Cohelm Agents.json"),
        json!({ "allowed": [TEST_AGENT] }).to_string(),
    )
    .unwrap();

    let mut helper = cohelm(&helper_exe, &profile, addr, &format!("{site}/sign-in"))
        .spawn()
        .expect("the installed Helper starts");

    let agent = connect(&format!("http://{addr}/mcp"), &mut helper).await;
    let mut pages = String::new();
    let mut last = None;
    for _ in 0..100 {
        let result = agent
            .call_tool(CallToolRequestParams::new("list_pages").with_arguments(args(json!({}))))
            .await
            .expect("list_pages");
        pages = text_of(&result);
        last = Some(result);
        if pages.contains("/sign-in") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        pages.contains("/sign-in"),
        "the person's tab is listed:\n{last:#?}\nHelper log:\n{}",
        log_of(home.path())
    );
    let page_id: u64 = pages
        .lines()
        .find(|l| l.contains("/sign-in"))
        .and_then(|l| l.split(':').next()?.trim().parse().ok())
        .expect("tab has an id");
    call(
        &agent,
        "navigate_page",
        json!({ "pageId": page_id, "type": "url", "url": format!("{site}/account") }),
    )
    .await;
    let snapshot = call(&agent, "take_snapshot", json!({ "pageId": page_id })).await;
    assert!(
        snapshot.contains("Signed in as Ada"),
        "Agent works on the person's session:\n{snapshot}"
    );
    call(
        &agent,
        "navigate_page",
        json!({ "pageId": page_id, "type": "url", "url": format!("{site}/whoami") }),
    )
    .await;
    let seen = call(&agent, "take_snapshot", json!({ "pageId": page_id })).await;
    assert!(seen.contains("Chrome/"), "site sees Chrome:\n{seen}");
    assert!(
        !seen.to_lowercase().contains("cohelm"),
        "site sees no Cohelm name:\n{seen}"
    );

    // A risky step waits at a Pause. Nobody answers here, so it's blocked
    // when the installed app's wait runs out, and never reaches the page.
    call(
        &agent,
        "navigate_page",
        json!({ "pageId": page_id, "type": "url", "url": format!("{site}/compose") }),
    )
    .await;
    let compose = call(&agent, "take_snapshot", json!({ "pageId": page_id })).await;
    let send = uid_of(&compose, "\"Send message\"");
    let held = tokio::time::timeout(
        Duration::from_secs(240),
        agent.call_tool(
            CallToolRequestParams::new("click")
                .with_arguments(args(json!({ "pageId": page_id, "uid": send }))),
        ),
    )
    .await
    .expect("an unanswered Pause ends")
    .expect("click");
    assert_eq!(held.is_error, Some(true), "{}", text_of(&held));
    assert!(
        text_of(&held).contains("Nobody answered the Pause"),
        "the step was held at a Pause:\n{}",
        text_of(&held)
    );
    let after = call(&agent, "take_snapshot", json!({ "pageId": page_id })).await;
    assert!(after.contains("Not sent"), "the step never ran:\n{after}");

    // The History, kept in the profile, has the Agent's steps and the Pause.
    let history = history_of(&profile);
    let has = |kind: &str, field: &str, value: &str| {
        history
            .iter()
            .any(|e| e["agent"] == TEST_AGENT && e["kind"] == kind && e[field] == value)
    };
    assert!(
        has("action", "tool", "take_snapshot"),
        "the History has the Agent's snapshot:\n{history:#?}"
    );
    assert!(
        history
            .iter()
            .any(|e| e["agent"] == TEST_AGENT && e["tool"] == "click" && e["outcome"] == "blocked"),
        "the History has the blocked click:\n{history:#?}"
    );
    assert!(
        has("pause", "answer", "timed out"),
        "the History has the unanswered Pause:\n{history:#?}"
    );

    // The installed Helper logs beside the profile.
    let mut logged = String::new();
    for _ in 0..150 {
        logged = log_of(home.path());
        if logged.contains("built-in extension") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        logged.contains("Cohelm's built-in extension is running"),
        "the built-in extension is running:\n{logged}"
    );

    // Starting Cohelm again, as opening a link with it would, hands the page
    // to the running browser and starts no second Helper.
    let second = tokio::time::timeout(
        Duration::from_secs(90),
        cohelm(
            &helper_exe,
            &profile,
            addr,
            &format!("{site}/account?again"),
        )
        .status(),
    )
    .await
    .expect("a second start returns")
    .expect("a second start runs");
    assert!(second.success(), "a second start hands over: {second}");
    for _ in 0..100 {
        pages = call(&agent, "list_pages", json!({})).await;
        if pages.contains("again") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        pages.contains("again"),
        "the running browser opened the page:\n{pages}"
    );

    agent.cancel().await.unwrap();
    quit(&mut helper).await;

    // The extension comes up again on the next start with the same profile.
    let mut helper = cohelm(&helper_exe, &profile, addr, &format!("{site}/sign-in"))
        .spawn()
        .expect("the installed Helper starts again");
    let agent = connect(&format!("http://{addr}/mcp"), &mut helper).await;
    let ready = "Cohelm's built-in extension is running";
    for _ in 0..150 {
        logged = log_of(home.path());
        if logged.matches(ready).count() >= 2 || logged.contains("didn't start") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        logged.matches(ready).count(),
        2,
        "the built-in extension runs on every start:\n{logged}"
    );
    agent.cancel().await.unwrap();
    quit(&mut helper).await;
}

/// The installed Helper, run as installed but with its own profile and port.
fn cohelm(
    exe: &std::path::Path,
    profile: &std::path::Path,
    addr: std::net::SocketAddr,
    page: &str,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(exe);
    command
        .arg(page)
        .env("COHELM_PROFILE_DIR", profile)
        .env("COHELM_HELPER_ADDR", addr.to_string())
        .env("COHELM_TABS", "all")
        .env_remove("COHELM_BROWSER")
        .env_remove("COHELM_EXTENSION_DIR")
        .env_remove("COHELM_DEVTOOLS_MCP")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// The uid of the first element whose snapshot line holds `text`.
fn uid_of(snapshot: &str, text: &str) -> String {
    snapshot
        .lines()
        .find(|l| l.contains(text))
        .and_then(|l| l.trim_start().strip_prefix("uid="))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("{text} in {snapshot}"))
        .to_owned()
}

/// The entries of the History the installed Helper keeps in the profile.
fn history_of(profile: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(profile.join("Cohelm History.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn log_of(home: &std::path::Path) -> String {
    std::fs::read_to_string(home.join("Helper.log")).unwrap_or_default()
}

/// The installed Helper may take a while on its first start.
async fn connect(url: &str, helper: &mut tokio::process::Child) -> Agent {
    for _ in 0..240 {
        if let Some(status) = helper.try_wait().unwrap() {
            panic!("the Helper exited early: {status}");
        }
        if let Ok(agent) = connect_as(TEST_AGENT, url).await {
            return agent;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the Helper didn't serve Agents within 2 minutes");
}

/// Ask the Helper to quit as the system would, so it closes the browser.
async fn quit(helper: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = helper.id() {
        // SAFETY: signals a child process this test started.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        if tokio::time::timeout(Duration::from_secs(15), helper.wait())
            .await
            .is_ok()
        {
            return;
        }
    }
    // Windows has no polite signal for a windowless program; end the Helper
    // and the browser it started.
    #[cfg(windows)]
    if let Some(pid) = helper.id() {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status();
    }
    let _ = helper.kill().await;
}
