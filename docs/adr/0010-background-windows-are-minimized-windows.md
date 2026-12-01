# Background windows are minimized windows of the same browser

An **Agent** works either on screen, in tabs alongside the person's, or in **Background windows**. The person picks for each Agent from the Agents list; until they do, a setting holds the default (`onScreen`, set by `COHELM_AGENT_MODE` until the setup wizard asks).

A Background window is an ordinary window of the same browser and profile, so it has the person's cookies and sessions. When an Agent in background mode asks Chrome DevTools MCP for a new page, the Helper rewrites that one `Target.createTarget` in its relay: a new window, minimized, opened in the background without focus. Each new page gets its own window, since the DevTools protocol can't open a tab in a chosen window. The Agent's page is its own, so it is shared with it as any page an Agent opens is (ADR 0009).

The Agents list shows each Background window with its Agent, its page and the Agent's latest tool. "Bring up" restores and focuses the window from the extension. The person then takes over the tab from the toolbar button as in any shared tab.

A **Pause** for an Agent that has a Background window open doesn't jump onto the screen: Cohelm's Pause window opens minimized, and the extension's worker raises a system notification (`chrome.notifications`, which needs the `notifications` permission and an icon). Clicking it brings the Pause up. If the notification can't be raised, the Pause comes up on screen as any Pause does. The notification goes when the Pause is answered or its window closes.

Whenever the Agents or the windows change, the Helper closes each Background window whose Agent isn't connected: it finished, its session timed out, or the person disconnected it. So a window that opens just as its Agent goes closes too.

## Considered options

- **Hidden or headless targets.** `Target.createTarget` can make a hidden tab, but it dies with the session that made it, and the person can never bring it up. A second headless browser would not share the person's sessions.
- **One Background window per Agent, with its pages as tabs.** Tidier, but the protocol has no way to open a tab in a given window, and moving tabs between windows from the extension races with the Agent's first steps.
- **Off-screen windows.** Placing a window off the screen hides it without minimizing, but it can land on a second display, and operating systems pull windows back on screen.

## Consequences

- A Background window still shows in the dock or taskbar, as a minimized window. That's what lets the person bring it up.
- Each page an Agent opens in the background is a window of its own; an Agent that opens many pages opens many windows.
- A Pause notifies when its Agent has any Background window open, even if the step is in a shared on-screen tab, because a Pause doesn't know which window its step is in.
- Notifications depend on the system allowing them for Cohelm. On Mac and Windows, that needs a check by hand on a real build.
- A Background window the person brought up stays a Background window: it still closes when its Agent goes.
