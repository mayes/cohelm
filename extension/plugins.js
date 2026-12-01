import { connect } from "./link.js";

const $ = (id) => document.getElementById(id);

function button(text, className, onClick) {
  const b = document.createElement("button");
  b.textContent = text;
  if (className) b.className = className;
  b.addEventListener("click", onClick);
  return b;
}

function fact(list, term, value) {
  const dt = document.createElement("dt");
  dt.textContent = term;
  const dd = document.createElement("dd");
  if (value instanceof Node) dd.append(value);
  else dd.textContent = value;
  list.append(dt, dd);
}

function code(text) {
  const c = document.createElement("code");
  c.textContent = text;
  return c;
}

/** What the plugin is doing, and whether it needs the person. */
function stateOf(plugin) {
  if (plugin.changed) return ["Changed since you approved it. Look again.", true];
  if (!plugin.approved) return ["Waiting for you to approve it", true];
  if (!plugin.on) return ["Off", false];
  if (plugin.problem) return [`Not running: ${plugin.problem}`, true];
  return [plugin.running ? "Running" : "Starting…", false];
}

function card(plugin) {
  const box = document.createElement("section");
  box.className = "plugin";
  box.dataset.plugin = plugin.name;

  const header = document.createElement("header");
  const name = document.createElement("span");
  name.className = "name";
  name.textContent = plugin.name;
  const version = document.createElement("span");
  version.className = "muted";
  version.textContent = plugin.version;
  const [says, attention] = stateOf(plugin);
  const state = document.createElement("span");
  state.className = attention ? "state attention" : "state";
  state.textContent = says;
  header.append(name, version, state);

  const facts = document.createElement("dl");
  fact(facts, "Sites", plugin.sites.join(", "));
  fact(facts, "Starts with", code(plugin.command.join(" ")));
  fact(facts, "Folder", code(plugin.dir));
  if (plugin.tools.length) fact(facts, "Tools", plugin.tools.join(", "));

  const actions = document.createElement("div");
  actions.className = "actions";
  if (!plugin.approved) {
    // The person approves the manifest they're looking at.
    const manifest = {
      name: plugin.name,
      version: plugin.version,
      command: plugin.command,
      sites: plugin.sites,
    };
    actions.append(
      button("Approve", "primary", () => send({ approvePlugin: { name: plugin.name, manifest } })),
    );
  } else {
    if (plugin.on && plugin.problem) {
      actions.append(
        button("Try again", "primary", () => send({ turnPlugin: { name: plugin.name, on: true } })),
      );
    }
    actions.append(
      button(plugin.on ? "Turn off" : "Turn on", "", () =>
        send({ turnPlugin: { name: plugin.name, on: !plugin.on } }),
      ),
    );
  }
  actions.append(button("Remove", "danger", () => send({ removePlugin: plugin.name })));

  box.append(header, facts, actions);
  if (plugin.approved) box.append(slot(plugin));
  return box;
}

/**
 * The plugin's connect slot: paired, with how it stands, or a form to pair
 * it with a service the person uses.
 */
function slot(plugin) {
  const part = document.createElement("div");
  part.className = "slot";
  if (plugin.connect) {
    const facts = document.createElement("dl");
    fact(facts, "Connects to", plugin.connect.host);
    fact(facts, "Now", plugin.connect.link ?? (plugin.running ? "Waiting to connect" : "Not while the plugin is off"));
    const actions = document.createElement("div");
    actions.className = "actions";
    actions.append(button("Unpair", "", () => send({ unpairPlugin: plugin.name })));
    part.append(facts, actions);
    return part;
  }
  const more = document.createElement("details");
  const summary = document.createElement("summary");
  summary.textContent = "Pair a service";
  const why = document.createElement("p");
  why.className = "muted";
  why.textContent =
    "A service you use can send this plugin jobs. Cohelm connects out to the address you give, and nothing connects in. Jobs run one at a time, only on the plugin's sites, only while Cohelm is open, and through your Pauses. Only what the page shows goes back.";
  const form = document.createElement("form");
  form.className = "pair";
  form.dataset.pair = plugin.name;
  const url = document.createElement("input");
  url.name = "url";
  url.type = "url";
  url.placeholder = "wss://…";
  url.autocomplete = "off";
  url.spellcheck = false;
  url.setAttribute("aria-label", "Address to connect to");
  const token = document.createElement("input");
  token.name = "token";
  token.type = "password";
  token.placeholder = "Pairing token";
  token.autocomplete = "off";
  token.setAttribute("aria-label", "Pairing token");
  const pair = document.createElement("button");
  pair.type = "submit";
  pair.textContent = "Pair";
  const error = document.createElement("p");
  error.className = "error";
  error.setAttribute("role", "alert");
  if (pairProblem?.plugin === plugin.name) {
    error.textContent = pairProblem.problem;
    more.open = true;
  }
  form.append(url, token, pair);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    send({ pairPlugin: { name: plugin.name, url: url.value.trim(), token: token.value.trim() } });
  });
  more.append(summary, why, form, error);
  part.append(more);
  return part;
}

/** The latest pairing that didn't take, to show beside its form. */
let pairProblem = null;

/** What the person is typing, kept when the cards are drawn again. */
function typed() {
  const kept = new Map();
  for (const input of $("plugins").querySelectorAll("input")) {
    const form = input.closest("[data-pair]");
    if (form && input.value) kept.set(`${form.dataset.pair}:${input.name}`, input.value);
  }
  for (const box of $("plugins").querySelectorAll("details[open]")) {
    kept.set(`${box.closest("[data-plugin]").dataset.plugin}:open`, true);
  }
  return kept;
}

function retype(kept) {
  for (const input of $("plugins").querySelectorAll("input")) {
    const form = input.closest("[data-pair]");
    const value = form && kept.get(`${form.dataset.pair}:${input.name}`);
    if (value) input.value = value;
  }
  for (const box of $("plugins").querySelectorAll("details")) {
    if (kept.get(`${box.closest("[data-plugin]").dataset.plugin}:open`)) box.open = true;
  }
}

const send = connect(
  (state) => {
    $("status").hidden = true;
    const plugins = state.plugins ?? [];
    $("empty").hidden = plugins.length > 0;
    pairProblem = state.pairProblem ?? null;
    const kept = typed();
    $("plugins").replaceChildren(...plugins.map(card));
    retype(kept);
    $("add-error").textContent = state.pluginProblem ?? "";
    if (adding && plugins.some((p) => p.dir === adding)) {
      $("folder").value = "";
      adding = null;
    }
  },
  {
    onMissing: () => {
      $("status").textContent = "Cohelm isn't running. Start Cohelm to manage plugins.";
    },
  },
);

$("add").addEventListener("submit", (event) => {
  event.preventDefault();
  const folder = $("folder").value.trim();
  if (!folder) {
    $("add-error").textContent = "Type the full path of the plugin's folder.";
    return;
  }
  adding = folder;
  send({ addPlugin: folder });
});

/** The folder the person last asked to add, cleared from the form once it's in the list. */
let adding = null;
