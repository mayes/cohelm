// Cohelm's toolbar button: a mark on every tab while an update is out, and
// "AI" on each tab an Agent is working in (ADR 0009). The worker sets it
// when the Helper asks, and so can any of Cohelm's pages when the worker
// isn't running.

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
export const mark = async ({ update, working }) => {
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

