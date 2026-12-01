# Tabs stay the person's until they share one

An **Agent** sees and works in a tab only when the person allows it. Under the default tab setting (`chosen`), that means a tab they shared from Cohelm's toolbar button, a tab an Agent opened itself, and a popup a shared tab opened. Under `all`, every tab is shared except those the person keeps back. The setup wizard asks which the person wants; until it lands, `COHELM_TABS` sets it.

The **Helper** enforces this in its relay between Chrome DevTools MCP and the browser's private pipe. Chrome DevTools MCP finds tabs by attaching to them, so the relay lets go of any attach to a tab that isn't shared, or to a page in one, however it was reached, and turns away a command aimed at one. Sharing a tab attaches to it on Chrome DevTools MCP's behalf, so it shows up in `list_pages`. Pages are tied to their tabs by watching which page attaches under which tab session; for a tab never shared, the Helper attaches briefly to look inside.

From the toolbar button the person can also **take over** a shared tab: the Helper lets go of it, the Agent's steps there fail with a reason, and it's gone from `list_pages` until the person **hands it back**, as it then stands. They can **stop sharing** a tab at any time. On its next tool call each Agent hears what changed, once, in a line that starts "Cohelm:". `list_pages` also says how many of the person's tabs aren't shared, so an Agent knows to ask.

While an Agent is attached to a tab, the toolbar button shows "AI" on it. The extension's worker sets the mark when the Helper asks, mapping pages to tabs with `chrome.debugger.getTargets()`, which needs the `debugger` permission. It never attaches, so Chromium's "is debugging this browser" bar doesn't show.

## Considered options

- **Every tab, as before.** Simplest, but an Agent then sees the person's mail, bank and everything else open. People want the sites they have on screen open to the AI, and other work kept to themselves, so the person chooses.
- **Separate windows for Agents only.** Cleaner to enforce, but it loses the point: sharing the sessions in the tabs the person already has open.
- **Ask Chrome DevTools MCP to filter.** It has no such setting, and a filter there would trust the client the person is guarding against.

## Consequences

- Chrome DevTools MCP still hears that private tabs exist, with their titles and addresses, through target events. It never attaches to them and no tool shows them, but a future version that reported targets would leak them. Filtering those events is follow-up work.
- A new tab an Agent asks for claims the next tab to appear, blank or at the address it asked for, within ten seconds. If the person opens one in that same moment, theirs could be shared by mistake.
- The "AI" mark shows only while Cohelm's toolbar button is pinned. It shares the button's badge color with the update mark.
- The Helper keeps a session open to the extension's worker, which keeps the worker running for as long as the Helper runs.
- After a hand back, the page may have a new id in `list_pages`, and the Agent is told to look again.
