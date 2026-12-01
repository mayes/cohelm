//! A plugin's connect slot: Cohelm connects out to an address the person
//! set, pairs with the token they gave, and runs the jobs that come back,
//! one at a time, as the plugin, on the plugin's own sites and through the
//! Pauses (ADR 0013). Nothing connects in, and it runs only while Cohelm is
//! open.
//!
//! Each message is one JSON text frame. Cohelm says
//! `{"type":"hello","plugin","version","sites"}` once connected, a job is
//! `{"type":"job","id","tool","arguments"}`, and Cohelm answers each one
//! with `{"type":"result","id","isError","content"}`.

use std::{collections::HashMap, sync::Arc, time::Duration};

use futures::{SinkExt, StreamExt};
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, ContentBlock},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};
use tokio_util::sync::CancellationToken;

use crate::plugins::{Plugins, Slot, TOOL_SEPARATOR};

/// The least time between two jobs, so a slot works at a person's pace.
pub(crate) const JOB_GAP: Duration = Duration::from_secs(1);
/// How long a slot waits before connecting again, at most.
const MOST_WAIT: Duration = Duration::from_secs(60);
/// How many jobs may wait their turn before the service is told to slow
/// down.
const MOST_WAITING: usize = 16;
/// The biggest message a slot takes.
const MOST_BYTES: usize = 1 << 20;

/// Keep each paired, running plugin's connect slot connected, until
/// `cancel`.
pub(crate) async fn run(plugins: Arc<Plugins>, mcp_url: String, cancel: CancellationToken) {
    let mut changed = plugins.watch();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    let mut open: HashMap<String, (Slot, CancellationToken)> = HashMap::new();
    loop {
        let wanted = plugins.slots();
        open.retain(|plugin, (slot, stop)| {
            let keep = wanted.contains(slot);
            if !keep {
                stop.cancel();
                plugins.set_link(plugin, None);
            }
            keep
        });
        for slot in wanted {
            if open.contains_key(&slot.plugin) {
                continue;
            }
            let stop = cancel.child_token();
            tokio::spawn(keep_connected(
                plugins.clone(),
                slot.clone(),
                mcp_url.clone(),
                stop.clone(),
            ));
            open.insert(slot.plugin.clone(), (slot, stop));
        }
        let woke = cancel
            .run_until_cancelled(async {
                tokio::select! {
                    r = changed.changed() => r.is_ok(),
                    _ = check.tick() => true,
                }
            })
            .await;
        if woke != Some(true) {
            for (plugin, (_, stop)) in open {
                stop.cancel();
                plugins.set_link(&plugin, None);
            }
            return;
        }
    }
}

/// Connect, run jobs until the connection ends, and connect again after a
/// wait that grows while it keeps failing.
async fn keep_connected(
    plugins: Arc<Plugins>,
    slot: Slot,
    mcp_url: String,
    stop: CancellationToken,
) {
    let host = slot.connect.host();
    let mut wait = Duration::from_secs(1);
    loop {
        plugins.set_link(&slot.plugin, Some(format!("Connecting to {host}")));
        let ended = stop
            .run_until_cancelled(connected(&plugins, &slot, &mcp_url))
            .await;
        let Some(ended) = ended else {
            return;
        };
        let link = match ended {
            Ok(worked) => {
                if worked {
                    wait = Duration::from_secs(1);
                }
                format!("{host} closed the connection")
            }
            Err(e) => {
                tracing::warn!("{}'s connect slot: {e}", slot.plugin);
                format!("Not connected to {host}: {e}")
            }
        };
        plugins.set_link(&slot.plugin, Some(link));
        if stop
            .run_until_cancelled(tokio::time::sleep(wait))
            .await
            .is_none()
        {
            return;
        }
        wait = (wait * 2).min(MOST_WAIT);
    }
}

/// One connection, until it ends: Ok(whether it got as far as pairing).
async fn connected(plugins: &Plugins, slot: &Slot, mcp_url: &str) -> Result<bool, String> {
    let mut request = slot
        .connect
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let pairing = HeaderValue::from_str(&format!("Bearer {}", slot.connect.token))
        .map_err(|_| "the pairing token can't be sent".to_owned())?;
    request.headers_mut().insert("authorization", pairing);
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MOST_BYTES))
        .max_frame_size(Some(MOST_BYTES));
    let (socket, _) = tokio_tungstenite::connect_async_with_config(request, Some(config), false)
        .await
        .map_err(|e| match e {
            tokio_tungstenite::tungstenite::Error::Http(answer) => {
                format!("it answered {}", answer.status())
            }
            e => e.to_string(),
        })?;
    let (mut out, mut incoming) = socket.split();

    // The slot uses Cohelm's tools as the plugin, through the same door as
    // the plugin itself.
    let cohelm: RunningService<RoleClient, ()> = ()
        .serve(StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(mcp_url.to_owned())
                .auth_header(slot.slot_token.clone()),
        ))
        .await
        .map_err(|e| format!("couldn't reach Cohelm's tools: {e}"))?;
    let manifest = plugins
        .manifest_of_agent(&format!("plugin:{}", slot.plugin))
        .ok_or("the plugin stopped")?;
    out.send(Message::text(
        json!({
            "type": "hello",
            "plugin": manifest.name,
            "version": manifest.version,
            "sites": manifest.sites,
        })
        .to_string(),
    ))
    .await
    .map_err(|e| e.to_string())?;
    let host = slot.connect.host();
    plugins.set_link(&slot.plugin, Some(format!("Connected to {host}")));
    tracing::info!("{}'s connect slot is connected to {host}", slot.plugin);

    // Jobs wait their turn here while one runs.
    let (jobs_in, mut jobs) = tokio::sync::mpsc::channel::<Value>(MOST_WAITING);
    let (answers_in, mut answers) = tokio::sync::mpsc::channel::<Value>(MOST_WAITING);
    let worker = {
        let answers_in = answers_in.clone();
        let plugin = slot.plugin.clone();
        async move {
            while let Some(job) = jobs.recv().await {
                let answer = run_job(&cohelm, &plugin, job).await;
                if answers_in.send(answer).await.is_err() {
                    break;
                }
                tokio::time::sleep(JOB_GAP).await;
            }
            let _ = cohelm.cancel().await;
        }
    };
    // Stopped with the connection, even mid-job.
    let _worker = AbortOnDrop(tokio::spawn(worker));
    let ended = loop {
        tokio::select! {
            message = incoming.next() => {
                let text = match message {
                    None => break Ok(true),
                    Some(Err(e)) => break Err(e.to_string()),
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) => break Ok(true),
                    // Pings are answered by the socket itself.
                    Some(Ok(_)) => continue,
                };
                let job: Value = serde_json::from_str(&text).unwrap_or_default();
                if job["type"] != "job" {
                    continue;
                }
                if let Err(full) = jobs_in.try_send(job) {
                    let job = full.into_inner();
                    let busy = refused(&job["id"], "too many jobs are waiting; send fewer at a time");
                    if answers_in.send(busy).await.is_err() {
                        break Ok(true);
                    }
                }
            }
            Some(answer) = answers.recv() => {
                if let Err(e) = out.send(Message::text(answer.to_string())).await {
                    break Err(e.to_string());
                }
            }
        }
    };
    let _ = out.close().await;
    ended
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Run one job as the plugin, and say what came of it.
async fn run_job(cohelm: &RunningService<RoleClient, ()>, plugin: &str, job: Value) -> Value {
    let id = job["id"].clone();
    let Some(tool) = job["tool"].as_str().filter(|t| !t.is_empty()) else {
        return refused(&id, "a job names a tool");
    };
    if tool.contains(TOOL_SEPARATOR) {
        return refused(&id, "a job uses Cohelm's own browser tools, not a plugin's");
    }
    let mut request = CallToolRequestParams::new(tool.to_owned());
    match &job["arguments"] {
        Value::Null => {}
        Value::Object(arguments) => request = request.with_arguments(arguments.clone()),
        _ => return refused(&id, "a job's arguments are an object"),
    }
    tracing::info!("{plugin}'s connect slot runs {tool}");
    match cohelm.call_tool(request).await {
        Ok(result) => answer(&id, &result),
        Err(e) => refused(&id, &e.to_string()),
    }
}

fn answer(id: &Value, result: &CallToolResult) -> Value {
    json!({
        "type": "result",
        "id": id,
        "isError": result.is_error == Some(true),
        "content": result.content,
    })
}

fn refused(id: &Value, why: &str) -> Value {
    answer(id, &CallToolResult::error(vec![ContentBlock::text(why)]))
}

#[cfg(test)]
mod tests {
    use crate::plugins::Connect;

    #[test]
    fn a_slot_connects_out_only_to_a_safe_address() {
        assert!(Connect::new("wss://jobs.example.com/cohelm", "t0ken").is_ok());
        assert!(Connect::new("ws://127.0.0.1:9000/jobs", "t0ken").is_ok());
        assert!(Connect::new("ws://localhost:9000/jobs", "t0ken").is_ok());
        assert!(
            Connect::new("ws://jobs.example.com/", "t0ken").is_err(),
            "not in the clear"
        );
        assert!(Connect::new("https://jobs.example.com/", "t0ken").is_err());
        assert!(Connect::new("wss://me:pw@jobs.example.com/", "t0ken").is_err());
        assert!(
            Connect::new("wss://jobs.example.com/", " ").is_err(),
            "a token"
        );
        assert!(Connect::new("wss://jobs.example.com/", "two words").is_err());
        assert_eq!(
            Connect::new(" wss://jobs.example.com/x ", "t")
                .unwrap()
                .host(),
            "jobs.example.com"
        );
    }
}
