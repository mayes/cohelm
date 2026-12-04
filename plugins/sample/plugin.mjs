// A sample Cohelm plugin, with no dependencies beyond Node.
//
// Cohelm starts it and talks MCP to it over stdin and stdout. Its tools show
// up for the person's Agents as sample__page_heading and sample__click. To do
// its work it calls Cohelm's own browser tools, over MCP at COHELM_MCP_URL
// with the secret in COHELM_PLUGIN_TOKEN, so each step runs in the person's
// own browser, with their sign-ins, through Cohelm's Pauses, and only on
// the sites its manifest names. See docs/plugins.md.

import { createInterface } from "node:readline";

const COHELM = process.env.COHELM_MCP_URL;
const TOKEN = process.env.COHELM_PLUGIN_TOKEN;
const PROTOCOL = "2025-06-18";

// ---- Calling Cohelm's tools ------------------------------------------------

let session = null;
let nextId = 1;

/** Send one JSON-RPC message to Cohelm and return its answer, if any. */
async function post(message) {
  const headers = {
    "content-type": "application/json",
    accept: "application/json, text/event-stream",
    authorization: `Bearer ${TOKEN}`,
    "mcp-protocol-version": PROTOCOL,
  };
  if (session) headers["mcp-session-id"] = session;
  const response = await fetch(COHELM, { method: "POST", headers, body: JSON.stringify(message) });
  if (!response.ok && response.status !== 202) {
    throw new Error(`Cohelm answered ${response.status}`);
  }
  session = response.headers.get("mcp-session-id") ?? session;
  if (message.id === undefined) return null;
  const text = await response.text();
  if ((response.headers.get("content-type") ?? "").includes("text/event-stream")) {
    // Server-sent events: the answer is the data line with our id.
    for (const line of text.split(/\r?\n/)) {
      if (!line.startsWith("data:")) continue;
      const data = line.slice(5).trim();
      if (!data) continue;
      const parsed = JSON.parse(data);
      if (parsed.id === message.id) return parsed;
    }
    throw new Error("Cohelm's answer had no result");
  }
  return JSON.parse(text);
}

async function request(method, params) {
  const answer = await post({ jsonrpc: "2.0", id: nextId++, method, params });
  if (answer.error) throw new Error(answer.error.message);
  return answer.result;
}

let ready = null;
function connected() {
  ready ??= (async () => {
    await request("initialize", {
      protocolVersion: PROTOCOL,
      capabilities: {},
      clientInfo: { name: "cohelm-sample-plugin", version: "0.1.0" },
    });
    await post({ jsonrpc: "2.0", method: "notifications/initialized" });
  })().catch((e) => {
    ready = null;
    throw e;
  });
  return ready;
}

/** Call one of Cohelm's browser tools. */
async function cohelm(name, args) {
  await connected();
  const result = await request("tools/call", { name, arguments: args });
  const text = (result.content ?? [])
    .filter((c) => c.type === "text")
    .map((c) => c.text)
    .join("\n");
  if (result.isError) throw new Error(text);
  return { text, structured: result.structuredContent };
}

// ---- This plugin's tools -----------------------------------------------------

const tools = {
  page_heading: {
    description: "Open a page on one of this plugin's sites and read its main heading.",
    inputSchema: {
      type: "object",
      properties: { url: { type: "string", description: "The page's address." } },
      required: ["url"],
    },
    async run({ url }) {
      const opened = await cohelm("new_page", { url });
      const pages = opened.structured?.pages ?? [];
      const page = pages.find((p) => p.selected) ?? pages.find((p) => p.url === url);
      const pageId =
        page?.id ??
        Number(opened.text.split("\n").find((l) => l.includes("[selected]"))?.split(":")[0]);
      const seen = await cohelm("take_snapshot", { pageId });
      const heading =
        seen.text.match(/heading "([^"]*)"/)?.[1] ?? seen.text.match(/RootWebArea "([^"]*)"/)?.[1];
      return `pageId ${pageId}: ${heading ?? "(no heading)"}`;
    },
  },
  click: {
    description: "Click an element on a page of this plugin's sites. Risky clicks wait for the person.",
    inputSchema: {
      type: "object",
      properties: {
        pageId: { type: "number", description: "The page, as list_pages gives it." },
        uid: { type: "string", description: "The element, from a snapshot of the page." },
      },
      required: ["pageId", "uid"],
    },
    async run({ pageId, uid }) {
      const done = await cohelm("click", { pageId, uid });
      return done.text || "Clicked.";
    },
  },
};

// ---- Serving MCP to Cohelm over stdio --------------------------------------

function send(message) {
  process.stdout.write(`${JSON.stringify(message)}\n`);
}

async function answer(message) {
  const { id, method, params } = message;
  switch (method) {
    case "initialize":
      return {
        protocolVersion: params?.protocolVersion ?? PROTOCOL,
        capabilities: { tools: {} },
        serverInfo: { name: "sample", version: "0.1.0" },
      };
    case "ping":
      return {};
    case "tools/list":
      return {
        tools: Object.entries(tools).map(([name, t]) => ({
          name,
          description: t.description,
          inputSchema: t.inputSchema,
        })),
      };
    case "tools/call": {
      const tool = tools[params?.name];
      if (!tool) throw Object.assign(new Error(`No tool ${params?.name}`), { code: -32602 });
      try {
        const text = await tool.run(params.arguments ?? {});
        return { content: [{ type: "text", text }] };
      } catch (e) {
        return { content: [{ type: "text", text: String(e.message ?? e) }], isError: true };
      }
    }
    default:
      if (id === undefined) return undefined;
      throw Object.assign(new Error(`No method ${method}`), { code: -32601 });
  }
}

createInterface({ input: process.stdin }).on("line", async (line) => {
  if (!line.trim()) return;
  let message;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  if (message.id === undefined) return; // A notification.
  try {
    send({ jsonrpc: "2.0", id: message.id, result: await answer(message) });
  } catch (e) {
    send({ jsonrpc: "2.0", id: message.id, error: { code: e.code ?? -32603, message: e.message } });
  }
});
