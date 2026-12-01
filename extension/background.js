// Cohelm's built-in extension. The Helper loads it into every Cohelm window.
// Its pages (allow.html, pause.html, agents.html) talk to the Helper over its
// private DevTools pipe (see link.js). This worker sets the toolbar button,
// when the Helper asks: a mark while an update is out, and "AI" on each tab
// an Agent is working in (ADR 0009).
//
// A service worker runs only for an event, so it listens for each start of the
// browser as well as for being installed; the Helper looks for it running and
// stays attached to it, which keeps it running.
import { mark, markAgain } from "./mark.js";

const ready = () => console.info("Cohelm extension ready");
chrome.runtime.onInstalled.addListener(ready);
chrome.runtime.onStartup.addListener(ready);

// Called by the Helper. Returns true once the button shows what it asked;
// false while a page isn't in a tab yet, so the Helper asks again.
globalThis.cohelmMark = mark;

// Chrome clears a tab's own mark when the tab loads a page, as it does when
// an Agent opens a link there. Its loading state changes after that, so the
// worker puts "AI" back then. The Helper still marks afresh on its own news.
chrome.tabs.onUpdated.addListener((tabId, change) => {
  if (change.status !== undefined) markAgain(tabId);
});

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
