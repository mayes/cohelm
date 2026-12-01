import { connect, copy } from "./link.js";

const $ = (id) => document.getElementById(id);

function row(name, tag, ...controls) {
  const line = document.createElement("div");
  line.className = "row";
  line.dataset.agent = name;
  const label = document.createElement("span");
  label.className = "name";
  label.textContent = name;
  line.append(label);
  if (tag) {
    const note = document.createElement("span");
    note.className = "tag";
    note.textContent = tag;
    line.append(note);
  }
  line.append(...controls.filter(Boolean));
  return line;
}

function action(text, className, onClick) {
  const button = document.createElement("button");
  button.textContent = text;
  if (className) button.className = className;
  button.addEventListener("click", onClick);
  return button;
}

// The page in the tab this button was pressed in, as the Helper names it.
const thisTab = (async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab) return null;
  const targets = await chrome.debugger.getTargets();
  const page = targets.find((t) => t.type === "page" && t.tabId === tab.id);
  return page ? { page: page.id, url: page.url } : null;
})().catch(() => null);

const OWN_PAGE = /^(chrome|chrome-extension|chrome-untrusted|devtools|about):/i;

const TAB_STATES = {
  private: "Agents can't see this tab.",
  shared: "Agents may work in this tab.",
  working: "An Agent is working in this tab.",
  takenOver: "You've taken over this tab. Agents wait until you hand it back.",
};

async function showTab(tabs) {
  const tab = await thisTab;
  $("tab-part").hidden = false;
  if (!tab || (OWN_PAGE.test(tab.url) && tab.url !== "about:blank")) {
    $("tab-state").textContent = "This is one of the browser's own pages. Agents can't use it.";
    $("tab-actions").replaceChildren();
    return;
  }
  const known = tabs.pages[tab.page];
  const state = known?.state ?? (tabs.policy === "all" ? "shared" : "private");
  const working = known?.working ?? false;
  $("tab-state").textContent = TAB_STATES[state === "shared" && working ? "working" : state];
  const act = (label, name, className) =>
    action(label, className, () => send({ tab: { act: name, page: tab.page } }));
  const buttons = {
    private: [act("Share with Agents", "share", "primary")],
    shared: [act("Take over", "takeOver", "primary"), act("Stop sharing", "unshare", "")],
    takenOver: [act("Hand back", "handBack", "primary"), act("Stop sharing", "unshare", "")],
  };
  $("tab-actions").replaceChildren(...buttons[state]);
}

const MODES = { onScreen: "On screen", background: "Background" };

// The person's pick of where an Agent works, defaulting to their setting.
function modePicker(name, picked, fallback) {
  const select = document.createElement("select");
  select.className = "mode";
  select.title = `Where ${name} works`;
  for (const [value, label] of Object.entries(MODES)) {
    select.append(new Option(label, value, false, value === (picked ?? fallback)));
  }
  select.addEventListener("change", () => send({ mode: { agent: name, mode: select.value } }));
  return select;
}

// Bring a Background window to the front, on the Agent's tab.
async function bringUp(page) {
  const target = (await chrome.debugger.getTargets()).find(
    (t) => t.id === page && t.tabId !== undefined,
  );
  if (!target) return;
  const tab = await chrome.tabs.get(target.tabId);
  await chrome.windows.update(tab.windowId, { state: "normal", focused: true });
  await chrome.tabs.update(tab.id, { active: true });
}

function showWindows(windows) {
  $("windows-part").hidden = windows.length === 0;
  $("windows").replaceChildren(
    ...windows.map((w) => {
      const line = row(
        w.title || w.url || "New tab",
        [w.agent, w.doing].filter(Boolean).join(" · "),
        action("Bring up", "", () => bringUp(w.page)),
      );
      line.dataset.page = w.page;
      return line;
    }),
  );
}

let details = {};
const send = connect((state) => {
  showTab(state.tabs);
  const { asking, connected, allowed, declined, modes } = state.agents;
  $("status").hidden = true;
  $("lists").hidden = false;
  $("connect").hidden = false;

  $("asking-part").hidden = asking.length === 0;
  $("asking").replaceChildren(...asking.map((name) => row(name, "waiting for you")));

  $("allowed").replaceChildren(
    ...allowed.map((name) =>
      row(
        name,
        connected.includes(name) ? "connected" : "",
        modePicker(name, modes?.[name], state.defaultMode),
        action("Disconnect", "danger", () => send({ disconnect: name })),
      ),
    ),
  );
  showWindows(state.background ?? []);
  $("none").hidden = allowed.length > 0 || asking.length > 0;

  $("declined-part").hidden = declined.length === 0;
  $("declined").replaceChildren(
    ...declined.map((name) => row(name, "", action("Allow", "", () => send({ allowAgain: name })))),
  );

  const update = state.update;
  $("update").hidden = !update;
  if (update) {
    $("update-version").textContent = update.version;
    $("current-version").textContent = state.version;
    $("update-download").href = update.download;
    $("update-notes").href = update.notes;
  }

  details = state.connect;
  for (const key of ["url", "claudeCode", "json"]) $(key).textContent = details[key];
}, {
  onMissing: () => {
    $("status").textContent = "Cohelm isn't running. Start Cohelm to manage Agents.";
  },
});

// Open the history, the Setup wizard and the Plugins page in tabs of their
// own, not in the toolbar popup.
for (const id of ["history", "setup", "plugins"]) {
  $(id).addEventListener("click", (event) => {
    event.preventDefault();
    chrome.tabs.create({ url: chrome.runtime.getURL(`${id}.html`) });
  });
}

for (const button of document.querySelectorAll("[data-copy]")) {
  button.addEventListener("click", () => copy(details[button.dataset.copy] ?? "", button));
}
