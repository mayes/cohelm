//! A local plugin the person approves adds tools for Agents and works in the
//! person's own browser, as itself, on its own sites, through the Pauses and
//! into the history (ADR 0013). Needs a Chromium build, as attach.rs does,
//! and Node, which runs the sample plugin.

use std::{path::Path, time::Duration};

use axum::{
    Router,
    extract::{State, WebSocketUpgrade, ws},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use cohelm_helper::{BrowserProbe, start};
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

mod common;
use common::{TEST_AGENT, args, call, connect_as, helper_config, start_site, test_chrome, text_of};

/// The sample plugin, copied where the test can point it at its own site.
fn sample_plugin(into: &Path) -> std::path::PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/sample");
    let dir = into.join("sample");
    std::fs::create_dir(&dir).unwrap();
    std::fs::copy(from.join("plugin.mjs"), dir.join("plugin.mjs")).unwrap();
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(from.join("cohelm-plugin.json")).unwrap())
            .unwrap();
    manifest["sites"] = json!(["127.0.0.1"]);
    std::fs::write(dir.join("cohelm-plugin.json"), manifest.to_string()).unwrap();
    dir
}

/// Run `script` in Cohelm's Plugins page until it gives something other
/// than null.
async fn in_plugins_page(probe: &BrowserProbe, what: &str, script: &str) -> Value {
    let script =
        format!("(async () => {{ const $ = (id) => document.getElementById(id); {script} }})()");
    for _ in 0..common::PAGE_TRIES {
        let shown = probe
            .run_in_cohelm_page("plugins.html", &script)
            .await
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        if !shown.is_null() {
            return shown;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the Plugins page never showed {what}");
}

async fn tool_names(agent: &common::Agent) -> Vec<String> {
    agent
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect()
}

#[tokio::test]
async fn an_approved_plugin_works_on_its_sites_through_the_pauses() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let site = start_site().await;
    let folders = tempfile::tempdir().unwrap();
    let plugin = sample_plugin(folders.path());
    let profile = tempfile::tempdir().unwrap();
    let helper = start(helper_config(
        chrome,
        profile.path(),
        &format!("{site}/sign-in"),
    ))
    .await
    .expect("Helper starts");
    let probe = helper.probe();
    helper.agents().answer(TEST_AGENT, true);
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();

    // The person adds the plugin's folder. It does nothing until they
    // approve what it says it is.
    probe.open_cohelm_page("plugins.html").await.unwrap();
    in_plugins_page(
        &probe,
        "the add form",
        &format!(
            "if (!globalThis.cohelmSend) return null; $('folder').value = {dir}; \
             $('add').requestSubmit(); return true;",
            dir = json!(plugin.display().to_string()),
        ),
    )
    .await;
    let waiting = in_plugins_page(
        &probe,
        "the plugin waiting",
        "const card = document.querySelector('[data-plugin=sample]'); \
         return card ? card.textContent : null;",
    )
    .await;
    assert!(
        waiting.as_str().unwrap().contains("Waiting for you"),
        "{waiting}"
    );
    assert!(
        !tool_names(&agent)
            .await
            .iter()
            .any(|t| t.starts_with("sample__")),
        "no tools before the person approves it"
    );
    in_plugins_page(
        &probe,
        "the Approve button",
        "const card = document.querySelector('[data-plugin=sample]'); \
         const approve = [...card.querySelectorAll('button')].find(b => b.textContent === 'Approve'); \
         if (!approve) return null; approve.click(); return true;",
    )
    .await;
    in_plugins_page(
        &probe,
        "the plugin running",
        "const card = document.querySelector('[data-plugin=sample]'); \
         return card && card.textContent.includes('page_heading') || null;",
    )
    .await;

    // Its tools are there for Agents, named by the plugin.
    let tools = tool_names(&agent).await;
    for tool in ["sample__page_heading", "sample__click"] {
        assert!(tools.iter().any(|t| t == tool), "{tool} in {tools:?}");
    }

    // It works in the person's browser, on its own site.
    let read = call(
        &agent,
        "sample__page_heading",
        json!({ "url": format!("{site}/compose") }),
    )
    .await;
    assert!(read.contains("Compose"), "{read}");
    let id: u64 = read
        .strip_prefix("pageId ")
        .and_then(|r| r.split(':').next())
        .and_then(|id| id.trim().parse().ok())
        .unwrap_or_else(|| panic!("a pageId in {read}"));

    // Only there.
    let elsewhere = site.replace("127.0.0.1", "localhost");
    let refused = agent
        .call_tool(
            CallToolRequestParams::new("sample__page_heading")
                .with_arguments(args(json!({ "url": format!("{elsewhere}/compose") }))),
        )
        .await
        .unwrap();
    assert_eq!(refused.is_error, Some(true));
    assert!(
        text_of(&refused).contains("its own sites"),
        "{}",
        text_of(&refused)
    );

    // Its risky steps wait at a Pause, under its own name.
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
                    CallToolRequestParams::new("sample__click")
                        .with_arguments(args(json!({ "pageId": id, "uid": send }))),
                )
                .await
                .unwrap()
        }
    });
    let mut changed = helper.pauses().watch();
    let waiting = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(waiting) = helper.pauses().waiting().first() {
                return waiting.clone();
            }
            changed.changed().await.unwrap();
        }
    })
    .await
    .expect("a Pause waits for the person");
    assert_eq!(waiting.agent, "plugin:sample");
    helper.pauses().answer(waiting.id, true);
    let clicked = held.await.unwrap();
    assert_ne!(clicked.is_error, Some(true), "{}", text_of(&clicked));
    let after = call(&agent, "take_snapshot", json!({ "pageId": id })).await;
    assert!(after.contains("Message sent"), "{after}");

    // The history has the Agent's call of the plugin, and the plugin's own
    // steps and Pause.
    let entries = helper.history().entries();
    let has = |agent: &str, field: &str, value: &str| {
        entries
            .iter()
            .any(|e| e["agent"] == agent && e[field] == value)
    };
    assert!(has(TEST_AGENT, "tool", "sample__click"), "{entries:?}");
    assert!(has("plugin:sample", "tool", "click"), "{entries:?}");
    assert!(has("plugin:sample", "answer", "allowed"), "{entries:?}");

    // No one else can use the plugin's name.
    let pretender = connect_as("plugin:sample", &helper.mcp_url).await.unwrap();
    let refused = pretender
        .call_tool(CallToolRequestParams::new("list_pages"))
        .await
        .unwrap();
    assert_eq!(refused.is_error, Some(true));
    assert!(helper.agents().snapshot().asking.is_empty());
    pretender.cancel().await.unwrap();

    // When its manifest changes, it stops until the person looks again.
    let manifest_file = plugin.join("cohelm-plugin.json");
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_file).unwrap()).unwrap();
    manifest["version"] = json!("0.2.0");
    std::fs::write(&manifest_file, manifest.to_string()).unwrap();
    let mut stopped = false;
    for _ in 0..150 {
        if helper.plugins()[0]["changed"] == true
            && !tool_names(&agent)
                .await
                .iter()
                .any(|t| t.starts_with("sample__"))
        {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(stopped, "a changed plugin stops: {}", helper.plugins());
    assert!(helper.approve_plugin("sample"));
    let mut back = false;
    for _ in 0..200 {
        if tool_names(&agent)
            .await
            .iter()
            .any(|t| t == "sample__click")
        {
            back = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(back, "approved again, it runs: {}", helper.plugins());

    // Turned off, its tools go.
    helper.turn_plugin("sample", false);
    let mut gone = false;
    for _ in 0..100 {
        if !tool_names(&agent)
            .await
            .iter()
            .any(|t| t.starts_with("sample__"))
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "the plugin's tools go when it's off");
    assert_eq!(helper.plugins()[0]["running"], false);

    agent.cancel().await.unwrap();
    helper.stop().await;
}

/// A service the person uses, standing in for one hosted elsewhere: it
/// takes Cohelm's connection when it pairs with `PAIRING`, and hands the
/// test what Cohelm says and a way to send it jobs.
const PAIRING: &str = "pairing-token-for-the-test";

struct Service {
    url: String,
    said: mpsc::UnboundedReceiver<Value>,
    jobs: mpsc::UnboundedSender<Value>,
}

#[derive(Clone)]
struct Line {
    said: mpsc::UnboundedSender<Value>,
    jobs: std::sync::Arc<Mutex<mpsc::UnboundedReceiver<Value>>>,
}

async fn take_connection(
    State(line): State<Line>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some(&format!("Bearer {PAIRING}"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    upgrade.on_upgrade(move |mut socket| async move {
        let mut jobs = line.jobs.lock().await;
        loop {
            tokio::select! {
                message = socket.recv() => match message {
                    Some(Ok(ws::Message::Text(text))) => {
                        let _ = line.said.send(serde_json::from_str(&text).unwrap());
                    }
                    Some(Ok(_)) => {}
                    _ => {
                        let _ = line.said.send(json!({ "type": "closed" }));
                        return;
                    }
                },
                Some(job) = jobs.recv() => {
                    if socket.send(ws::Message::text(job.to_string())).await.is_err() {
                        return;
                    }
                }
            }
        }
    })
}

async fn start_service() -> Service {
    let (said_in, said) = mpsc::unbounded_channel();
    let (jobs, jobs_out) = mpsc::unbounded_channel();
    let line = Line {
        said: said_in,
        jobs: std::sync::Arc::new(Mutex::new(jobs_out)),
    };
    let app = Router::new()
        .route("/jobs", get(take_connection))
        .with_state(line);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Service {
        url: format!("ws://{addr}/jobs"),
        said,
        jobs,
    }
}

impl Service {
    async fn next(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(30), self.said.recv())
            .await
            .expect("Cohelm says something")
            .expect("Cohelm stays connected")
    }

    /// Send a job and wait for its result.
    async fn run(&mut self, id: &str, tool: &str, arguments: Value) -> Value {
        self.jobs
            .send(json!({ "type": "job", "id": id, "tool": tool, "arguments": arguments }))
            .unwrap();
        let result = self.next().await;
        assert_eq!(result["type"], "result", "{result}");
        assert_eq!(result["id"], id, "{result}");
        result
    }
}

fn result_text(result: &Value) -> String {
    result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn link_of(helper: &cohelm_helper::RunningHelper, says: &str) -> String {
    for _ in 0..200 {
        let link = helper.plugins()[0]["connect"]["link"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if link.contains(says) {
            return link;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the connect slot never said {says}: {}", helper.plugins());
}

#[tokio::test]
async fn a_paired_service_sends_jobs_through_the_connect_slot() {
    let Some(chrome) = test_chrome() else {
        return;
    };
    let site = start_site().await;
    let mut service = start_service().await;
    let folders = tempfile::tempdir().unwrap();
    let plugin = sample_plugin(folders.path());
    let profile = tempfile::tempdir().unwrap();
    let helper = start(helper_config(
        chrome,
        profile.path(),
        &format!("{site}/sign-in"),
    ))
    .await
    .expect("Helper starts");
    helper.add_plugin(&plugin).unwrap();
    assert!(helper.approve_plugin("sample"));

    // Only an address on this computer may be in the clear.
    assert!(
        helper
            .pair_plugin("sample", "ws://jobs.example.com/", PAIRING)
            .is_err()
    );
    // The service turns away a token it didn't give.
    helper
        .pair_plugin("sample", &service.url, "not-the-token")
        .unwrap();
    let link = link_of(&helper, "Not connected").await;
    assert!(link.contains("401"), "{link}");

    // Paired, Cohelm connects out and says which plugin it is.
    helper.pair_plugin("sample", &service.url, PAIRING).unwrap();
    let hello = service.next().await;
    assert_eq!(hello["type"], "hello", "{hello}");
    assert_eq!(hello["plugin"], "sample");
    assert_eq!(hello["sites"], json!(["127.0.0.1"]));
    link_of(&helper, "Connected").await;
    let shown = helper.plugins().to_string();
    assert!(!shown.contains(PAIRING), "the page never shows the token");

    // A job runs in the person's browser, on the plugin's site, and only
    // what the page shows comes back.
    let opened = service
        .run("1", "new_page", json!({ "url": format!("{site}/compose") }))
        .await;
    assert_eq!(opened["isError"], false, "{opened}");
    let id: u64 = result_text(&opened)
        .lines()
        .find(|l| l.contains("[selected]"))
        .and_then(|l| l.split(':').next())
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("the new page in {opened}"));
    let seen = service
        .run("2", "take_snapshot", json!({ "pageId": id }))
        .await;
    let seen_text = result_text(&seen);
    assert!(seen_text.contains("Compose"), "{seen}");

    // Not anywhere else.
    let elsewhere = site.replace("127.0.0.1", "localhost");
    let refused = service
        .run(
            "3",
            "new_page",
            json!({ "url": format!("{elsewhere}/compose") }),
        )
        .await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(result_text(&refused).contains("its own sites"), "{refused}");

    // A risky step waits at a Pause, under the plugin's name.
    let send = seen_text
        .lines()
        .find(|l| l.contains("\"Send message\""))
        .and_then(|l| l.trim_start().strip_prefix("uid="))
        .and_then(|l| l.split(' ').next())
        .unwrap_or_else(|| panic!("Send message in {seen_text}"))
        .to_owned();
    service
        .jobs
        .send(json!({ "type": "job", "id": "4", "tool": "click", "arguments": { "pageId": id, "uid": send } }))
        .unwrap();
    let mut changed = helper.pauses().watch();
    let waiting = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(waiting) = helper.pauses().waiting().first() {
                return waiting.clone();
            }
            changed.changed().await.unwrap();
        }
    })
    .await
    .expect("a Pause waits for the person");
    assert_eq!(
        waiting.agent, "plugin:sample via 127.0.0.1",
        "the slot asks as itself"
    );
    helper.pauses().answer(waiting.id, true);
    let clicked = service.next().await;
    assert_eq!(clicked["id"], "4", "{clicked}");
    assert_eq!(clicked["isError"], false, "{clicked}");

    // It sees only the pages on its own sites, though the person shares
    // others.
    helper.agents().answer(TEST_AGENT, true);
    let agent = connect_as(TEST_AGENT, &helper.mcp_url).await.unwrap();
    call(
        &agent,
        "new_page",
        json!({ "url": format!("{elsewhere}/account") }),
    )
    .await;
    let listed = service.run("6", "list_pages", json!({})).await;
    let listed_text = result_text(&listed);
    assert!(listed_text.contains("/compose"), "{listed}");
    assert!(!listed_text.contains("localhost"), "{listed}");
    agent.cancel().await.unwrap();

    // Nor files on this computer.
    let file = service
        .run(
            "7",
            "take_screenshot",
            json!({ "pageId": id, "filePath": folders.path().join("shot.png") }),
        )
        .await;
    assert_eq!(file["isError"], true, "{file}");
    assert!(!folders.path().join("shot.png").exists());

    // A plugin's own tools aren't for jobs.
    let not_for_jobs = service
        .run(
            "5",
            "sample__page_heading",
            json!({ "url": format!("{site}/compose") }),
        )
        .await;
    assert_eq!(not_for_jobs["isError"], true, "{not_for_jobs}");

    // Each job is in the history, as the plugin.
    let entries = helper.history().entries();
    let slot = |e: &&serde_json::Value| e["agent"] == "plugin:sample via 127.0.0.1";
    assert!(
        entries
            .iter()
            .filter(slot)
            .any(|e| e["kind"] == "pause" && e["answer"] == "allowed"),
        "the Pause, under the slot's name: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .filter(slot)
            .any(|e| e["tool"] == "click" && e["outcome"] == "done"),
        "the click it allowed: {entries:?}"
    );

    // With the plugin off, nothing stays connected.
    helper.turn_plugin("sample", false);
    assert_eq!(service.next().await["type"], "closed");

    helper.stop().await;
}
