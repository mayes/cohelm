//! A newer Cohelm on GitHub shows as a notice in the Agents list, linking to
//! its notes and download, and nothing is downloaded. Needs a Chromium
//! build, as attach.rs does.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::{Json, Router, routing::get};
use cohelm_helper::{UpdateCheck, start};
use serde_json::{Value, json};

mod common;
use common::{helper_config, start_site, test_chrome};

const RELEASES: &str = "https://github.com/mayes/cohelm/releases";

// A slow Windows runner can take well over 15 seconds to open a Cohelm page
// while a second browser starts beside it, so these tests run one at a time
// and give the page 45 seconds.
static ONE_BROWSER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const WAIT: Duration = Duration::from_secs(45);

/// Serve a one-release feed and count how often the Helper asks for it.
async fn start_feed(tag: &'static str) -> (String, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let app = Router::new().route(
        "/releases",
        get(move || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Json(json!([{
                    "tag_name": tag,
                    "draft": false,
                    "prerelease": false,
                    "html_url": format!("{RELEASES}/tag/{tag}"),
                    "assets": [],
                }]))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/releases"), asked)
}

#[tokio::test]
async fn a_newer_release_shows_in_the_agents_list() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let _one = ONE_BROWSER.lock().await;
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let mut config = helper_config(chrome, profile.path(), &format!("{site}/sign-in"));
    config.updates = Some(UpdateCheck {
        feed: start_feed("v99.0.0").await.0,
        first: Duration::ZERO,
        every: Duration::from_secs(3600),
        retry: Duration::from_millis(200),
    });
    let helper = start(config).await.expect("Helper starts");

    let probe = helper.probe();
    probe.open_cohelm_page("agents.html").await.unwrap();
    let mut shown = Value::Null;
    let mut last = String::new();
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        let read = probe
            .run_in_cohelm_page(
                "agents.html",
                "document.getElementById('update').hidden ? null : {
                    version: document.getElementById('update-version').textContent,
                    current: document.getElementById('current-version').textContent,
                    notes: document.getElementById('update-notes').href,
                    download: document.getElementById('update-download').href,
                }",
            )
            .await;
        last = format!("{read:?}");
        shown = read.ok().flatten().unwrap_or(Value::Null);
        if !shown.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let page = format!("{RELEASES}/tag/v99.0.0");
    assert_eq!(
        shown,
        json!({
            "version": "99.0.0",
            "current": env!("CARGO_PKG_VERSION"),
            "notes": page,
            // No download for this computer in the feed: the release page.
            "download": page,
        }),
        "last read: {last}"
    );
    assert_eq!(helper.update().unwrap().version, "99.0.0");
    helper.stop().await;
}

#[tokio::test]
async fn no_notice_when_this_cohelm_is_current() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let _one = ONE_BROWSER.lock().await;
    let site = start_site().await;
    let profile = tempfile::tempdir().unwrap();
    let mut config = helper_config(chrome, profile.path(), &format!("{site}/sign-in"));
    let current: &'static str = concat!("v", env!("CARGO_PKG_VERSION"));
    let (feed, asked) = start_feed(current).await;
    config.updates = Some(UpdateCheck {
        feed,
        first: Duration::ZERO,
        every: Duration::from_secs(3600),
        retry: Duration::from_millis(200),
    });
    let helper = start(config).await.expect("Helper starts");
    let probe = helper.probe();
    probe.open_cohelm_page("agents.html").await.unwrap();
    // Wait for the page to show the lists and for the check to read the feed.
    let mut ready = false;
    let mut last = String::new();
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        let read = probe
            .run_in_cohelm_page("agents.html", "!document.getElementById('lists').hidden")
            .await;
        last = format!("{read:?}");
        ready = read.ok().flatten() == Some(json!(true));
        if ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ready, "the Agents list never showed; last read: {last}");
    let deadline = Instant::now() + WAIT;
    while asked.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        asked.load(Ordering::SeqCst) > 0,
        "the update check never read the feed"
    );
    // The feed has answered: give the Helper and the page a moment to act on it.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let hidden = probe
        .run_in_cohelm_page("agents.html", "document.getElementById('update').hidden")
        .await
        .unwrap();
    assert_eq!(hidden, Some(json!(true)));
    assert_eq!(helper.update(), None);
    helper.stop().await;
}
