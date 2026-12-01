import { connect } from "./link.js";

const $ = (id) => document.getElementById(id);

const WHEN = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "short" });
const PLACE = { tab: "in a tab", background: "in a Background window" };

function entryRow(entry) {
  const line = document.createElement("div");
  line.className = "entry";
  line.dataset.kind = entry.kind;
  const when = document.createElement("time");
  when.dateTime = new Date(entry.at).toISOString();
  when.textContent = WHEN.format(entry.at);
  const what = document.createElement("span");
  what.className = "what";
  const result = document.createElement("span");
  if (entry.kind === "pause") {
    what.textContent = `Pause: ${entry.step}`;
    result.textContent = entry.answer;
    result.className = `result ${entry.answer === "allowed" ? "" : "blocked"}`;
  } else {
    what.textContent = `${entry.agent}: ${entry.tool.replaceAll("_", " ")}`;
    result.textContent = entry.outcome;
    result.className = `result ${entry.outcome}`;
  }
  const where = document.createElement("span");
  where.className = "where";
  where.textContent = [entry.site, PLACE[entry.place]].filter(Boolean).join(", ");
  line.append(when, what, result, where);
  return line;
}

function asking(yes) {
  $("clear").hidden = yes;
  $("confirm").hidden = !yes;
  $("cancel").hidden = !yes;
}

const send = connect(
  (state) => {
    $("status").hidden = true;
    const history = state.history ?? [];
    $("empty").hidden = history.length > 0;
    $("clear").disabled = history.length === 0;
    if (history.length === 0) asking(false);
    $("entries").replaceChildren(...history.map(entryRow));
  },
  {
    hello: { history: true },
    onMissing: () => {
      $("status").textContent = "Cohelm isn't running. Start Cohelm to see its history.";
    },
  },
);

$("clear").addEventListener("click", () => asking(true));
$("cancel").addEventListener("click", () => asking(false));
$("confirm").addEventListener("click", () => {
  asking(false);
  send({ clearHistory: true });
});
