# The history stays on the device, and holds no page content

The **Helper** keeps a **History** of each tool call an **Agent** makes and each **Pause** the person answers. An entry holds the time, the Agent, the tool or the Pause's step as the person was asked it, the site by its host, whether it was in a tab or a **Background window**, and how it ended: done, failed or blocked for a step; allowed, blocked, timed out or cancelled for a Pause.

It's a JSON Lines file in the browser profile (`Cohelm History.jsonl`), beside the Agents the person allowed, so it goes with the profile and nowhere else. The Helper never sends it anywhere. It keeps the newest 1,000 entries; the file grows by appending and is rewritten once it holds twice that.

The person opens it from the Agents list. The History page asks the Helper for it over the private pipe, as Cohelm's other pages do (ADR 0007), and gets the newest 200, newest first. "Clear history" asks once more, then empties the list and the file.

To name the site of a step that didn't look at its page for the Pause, the Helper asks Chrome DevTools MCP for `list_pages` first. That's one more quick call for steps such as `take_snapshot`; a new page needs none, since its address is in the call.

## Considered options

- **Keep full addresses, and what the Agent typed.** More to review, but the file would then hold the person's private pages and anything they let an Agent type, such as a message. The host is enough to see where an Agent was; the Pause's step says what it was about to do.
- **A database.** Search and paging come for free, but a file of lines is enough for 1,000 entries and adds no dependency.
- **Keep it in the browser's storage, from the extension.** Then a page could read it. The Helper holds it and hands it only to Cohelm's own pages.

## Consequences

- Steps from every Agent go in one history; the person can't clear one Agent's alone yet.
- The time is the computer's clock, shown in the person's own format.
- A step that Cohelm turned away before it reached the browser, such as opening a browser settings page, is kept as blocked, with no site.
- Calls from a client the person hasn't allowed, or is still being asked about, aren't kept: such a client could fill the history with noise and push out real entries.
- A Cohelm tab the person takes to a website stops getting anything from the Helper, the history included, and what that site sends over the pipe is ignored.
