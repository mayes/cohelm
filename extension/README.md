# Cohelm built-in extension

The small extension the Helper loads into Cohelm with `--load-extension`. It holds the prompt where the person allows a new Agent (`allow.html`), the Pause prompt (`pause.html`), the History page (`history.html`), the Setup wizard (`setup.html`, also the extension's options page), the Plugins page (`plugins.html`), where the person adds, approves, turns off and removes local plugins and pairs their connect slots, and the Agents list (`agents.html`, also the toolbar popup), where the person connects Agents, picks where each works, shares or takes over the tab they're on, and brings up Background windows. Its worker (`background.js`) marks the toolbar button and raises the notification for a Pause in a Background window.

Its permissions: `debugger`, only to map the Helper's page ids to tabs with `chrome.debugger.getTargets()` (it never attaches); `notifications`, for Pauses in Background windows; and `clipboardWrite`, for the Copy buttons.

The pages talk to the Helper only over its private DevTools pipe: the Helper attaches to each page and gives it `cohelmSend`, and calls the page's `cohelmReceive` with the newest lists (`link.js`, ADR 0007). The toolbar button's mark (`mark.js`) is set by the worker, or by an open Cohelm page when the worker isn't running.

Its ID is fixed by the public key in `manifest.json`, so the Helper and the tests can find its pages:

`dojelhkgldmdbffaafmofoilmbbacppo`

Only the public key is kept. The extension is always loaded unpacked, so no private key is needed. Changing the key changes the ID.

Chrome-branded builds dropped `--load-extension` in Chrome 137. Chromium, ungoogled-chromium and Chrome for Testing keep it, which is what Cohelm and its tests run on.
