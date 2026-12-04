import { connect, copy } from "./link.js";

const $ = (id) => document.getElementById(id);
const STEPS = ["import", "sign-in", "mode", "connect", "pause"];

let step = 0;
let details = {};
const sites = [];

function show(index) {
  step = Math.max(0, Math.min(index, STEPS.length - 1));
  const name = STEPS[step];
  document.body.dataset.step = name;
  for (const section of document.querySelectorAll("section[data-step]")) {
    section.hidden = section.dataset.step !== name;
  }
  for (const [i, dot] of document.querySelectorAll(".steps li").entries()) {
    dot.className = i < step ? "done" : i === step ? "now" : "";
  }
  $("back").hidden = step === 0;
  $("skip").hidden = step === STEPS.length - 1;
  $("next").textContent = step === STEPS.length - 1 ? "Done" : "Next";
}

async function finish() {
  const tab = await chrome.tabs.getCurrent();
  if (tab?.id !== undefined) chrome.tabs.remove(tab.id);
  else window.close();
}

/** The address to open for what the person typed, or an error to show. */
function siteFrom(text) {
  const typed = text.trim();
  if (!typed) return { error: "Type a site's address." };
  let url;
  try {
    url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed) ? typed : `https://${typed}`);
  } catch {
    return { error: "That isn't a web address." };
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    return { error: "Only web addresses, starting with https://." };
  }
  if (url.username || url.password) {
    return { error: "Leave your name and password out; sign in on the site." };
  }
  return { url: url.href, host: url.host };
}

function showSites() {
  $("sites").replaceChildren(
    ...sites.map((site, i) => {
      const item = document.createElement("li");
      const name = document.createElement("span");
      name.textContent = site.host;
      const remove = document.createElement("button");
      remove.textContent = "Remove";
      remove.addEventListener("click", () => {
        sites.splice(i, 1);
        showSites();
      });
      item.append(name, remove);
      return item;
    }),
  );
  $("open-sites").disabled = sites.length === 0;
}

const send = connect(
  (state) => {
    $("status").hidden = true;
    // Nothing is ticked until the person picks: the start-up setting isn't
    // their choice.
    for (const radio of document.querySelectorAll("input[name=mode]")) {
      radio.checked = state.defaultPicked && radio.value === state.defaultMode;
    }
    details = state.connect;
    for (const key of ["url", "claudeCode", "json"]) $(key).textContent = details[key];
    const { allowed, connected } = state.agents;
    const first = connected.find((name) => allowed.includes(name));
    const status = $("agent-status");
    status.classList.toggle("ok", Boolean(first));
    status.textContent = first
      ? `${first} is connected. You're ready.`
      : "Waiting for your first Agent. Cohelm asks you to allow it when it connects.";
  },
  {
    onMissing: () => {
      $("status").textContent = "Cohelm isn't running. Start Cohelm to finish setting up.";
    },
  },
);

$("import-bookmarks").addEventListener("click", () =>
  chrome.tabs.create({ url: "chrome://settings/importData" }),
);
$("import-passwords").addEventListener("click", () =>
  chrome.tabs.create({ url: "chrome://password-manager/settings" }),
);

$("add-site").addEventListener("submit", (event) => {
  event.preventDefault();
  const site = siteFrom($("site").value);
  $("site-error").textContent = site.error ?? "";
  if (site.error) return;
  if (!sites.some((s) => s.url === site.url)) sites.push(site);
  $("site").value = "";
  showSites();
});
$("open-sites").addEventListener("click", () => {
  for (const site of sites) chrome.tabs.create({ url: site.url, active: false });
});

for (const radio of document.querySelectorAll("input[name=mode]")) {
  radio.addEventListener("change", () => send({ defaultMode: radio.value }));
}

for (const button of document.querySelectorAll("[data-copy]")) {
  button.addEventListener("click", () => copy(details[button.dataset.copy] ?? "", button));
}

$("back").addEventListener("click", () => show(step - 1));
$("skip").addEventListener("click", () => show(step + 1));
$("next").addEventListener("click", () => (step === STEPS.length - 1 ? finish() : show(step + 1)));
$("skip-all").addEventListener("click", finish);

show(0);
