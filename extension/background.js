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

// Called by the Helper. Returns true once the button shows what it asked;
// false while a page isn't in a tab yet, so the Helper asks again. Every tab
// is set each time, so nothing rests on what this worker remembers: it may
// have restarted since the last call.
globalThis.cohelmMark = async ({ update, working }) => {
  await chrome.action.setBadgeText({ text: update ? "1" : "" });
  const marked = await tabsOf(working);
  const allFound = marked.size === new Set(working).size;
  for (const { id } of await chrome.tabs.query({})) {
    // null puts a tab back on the button every tab shows.
    const text = marked.has(id) ? AGENT_MARK : null;
    await chrome.action.setBadgeText({ tabId: id, text }).catch(() => {});
  }
  return allFound;
};

// A Pause's notification is named for the page the Pause waits in.
const PAUSE = "pause:";

// Bring the window holding a page to the front, on its tab.
async function bringUp(page) {
  const target = (await chrome.debugger.getTargets()).find(
    (t) => t.id === page && t.tabId !== undefined,
  );
  if (!target) return false;
  const tab = await chrome.tabs.get(target.tabId);
  await chrome.windows.update(tab.windowId, { state: "normal", focused: true });
  await chrome.tabs.update(tab.id, { active: true });
  return true;
}

// Called by the Helper when a Pause waits in a Background window.
globalThis.cohelmNotify = async ({ page, title, message }) => {
  await chrome.notifications.create(PAUSE + page, {
    type: "basic",
    iconUrl: "icon.png",
    title,
    message,
    priority: 2,
    requireInteraction: true,
  });
  return true;
};

// Called by the Helper once the Pause is answered or gone.
globalThis.cohelmUnnotify = async (page) => {
  await chrome.notifications.clear(PAUSE + page);
  return true;
};

chrome.notifications.onClicked.addListener(async (id) => {
  if (!id.startsWith(PAUSE)) return;
  await bringUp(id.slice(PAUSE.length)).catch(() => false);
  await chrome.notifications.clear(id);
});
