// Cohelm's built-in extension. The Helper loads it into every Cohelm window.
// Its pages (allow.html, pause.html, agents.html) talk to the Helper over its
// private DevTools pipe (see link.js). This worker sets the toolbar button,
// when the Helper asks: a mark while an update is out, and "AI" on each tab
// an Agent is working in (ADR 0009).
//
// A service worker runs only for an event, so it listens for each start of the
// browser as well as for being installed; the Helper looks for it running and
// stays attached to it, which keeps it running.
const ready = () => console.info("Cohelm extension ready");
chrome.runtime.onInstalled.addListener(ready);
chrome.runtime.onStartup.addListener(ready);

const AGENT_MARK = "AI";
let marked = new Set();

// The Helper names pages by their DevTools target; the button needs tabs.
async function tabsOf(pages) {
  const wanted = new Set(pages);
  const targets = await chrome.debugger.getTargets();
  return new Set(
    targets
      .filter((t) => t.type === "page" && wanted.has(t.id) && t.tabId !== undefined)
      .map((t) => t.tabId),
  );
}

// Called by the Helper. Returns true once the button shows what it asked.
globalThis.cohelmMark = async ({ update, working }) => {
  await chrome.action.setBadgeText({ text: update ? "1" : "" });
  const tabs = await tabsOf(working);
  for (const tabId of marked) {
    if (!tabs.has(tabId)) {
      // Back to the button every tab shows. A closed tab has nothing to clear.
      await chrome.action.setBadgeText({ tabId, text: null }).catch(() => {});
      const title = await chrome.action.getTitle({});
      await chrome.action.setTitle({ tabId, title }).catch(() => {});
    }
  }
  for (const tabId of tabs) {
    await chrome.action.setBadgeText({ tabId, text: AGENT_MARK }).catch(() => {});
    await chrome.action.setBadgeBackgroundColor({ tabId, color: "#2456d6" }).catch(() => {});
    await chrome.action
      .setTitle({ tabId, title: "Cohelm: an Agent is working in this tab" })
      .catch(() => {});
  }
  marked = tabs;
  return true;
};

