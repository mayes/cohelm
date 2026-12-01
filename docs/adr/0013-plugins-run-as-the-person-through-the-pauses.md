# Plugins run as the person, on their own sites, through the Pauses

A **Plugin** is a folder with a `cohelm-plugin.json` manifest: its name, version, the command that starts it, and the sites it works on. The person adds the folder's full path on the Plugins page. Cohelm keeps the folder's path and the person's answers in `Cohelm Plugins.json` in the profile, and never copies, uploads or updates a plugin.

A plugin does nothing until the person approves its manifest as the page shows it. The **Helper** approves only if the manifest on disk is still the one the person saw. It reads each manifest again every few seconds: if one changes, that plugin stops and waits for them again, and if its folder can't be read, the plugin stops and is kept, as last approved, until the folder is back. They can turn it off or remove it. A plugin's secret works only while it's added, on and as approved when it started.

Once approved, the Helper starts the plugin's command in its folder and speaks MCP with it over its standard input and output. Its tools are listed to every connected **Agent** as `<plugin>__<tool>`, with a line saying which plugin they're from. The Helper hands the plugin its own address and a fresh secret, and the plugin calls Cohelm's browser tools with that secret, as `plugin:<name>`. As that name:

- it works only on the sites its manifest names, their subdomains included: an address elsewhere, or a page elsewhere, is refused, and so is a new page with no address;
- it sees only the **Shared tabs** and **Background windows** an Agent would, and of those only the pages on its sites: other pages are taken out of every page list it gets;
- a step can't name a file on the computer, such as a screenshot's file path or a file to upload;
- its risky steps wait at a **Pause** under its own name, and every step goes into the **History**;
- it can't call any plugin's tools, its own included, so plugins can't chain through one another.

No Agent can use a plugin's name: a client that calls itself `plugin:…` without the secret is refused.

A plugin may also have a **Connect slot**. The person pairs it on the Plugins page with an address and a token the service gave them. The Helper then connects out to that address over WebSocket, `wss://`, or `ws://` only to this computer, and sends the token as a bearer token. Nothing connects in. The service sends jobs that name one of Cohelm's browser tools and its arguments; the Helper runs them one at a time, at least a second apart, through the same door the plugin uses, with a secret of the slot's own, so the same sites, Pauses and History apply. The slot works as `plugin:<name> via <host>`, so the person can tell at a Pause and in the History whether the plugin or the service asked. Only the tool's result, what the page shows, goes back. Jobs can't call a plugin's own tools. The slot runs only while the plugin is on and Cohelm is open, and connects again with a growing wait when the line drops.

## Considered options

- **Run plugins in a sandbox.** A plugin is a program the person chose to run on their own computer, like any other they install. A sandbox that holds on Mac and Windows is a large project of its own, and a weak one would promise more than it keeps. The approval and the warning on the page say plainly that a plugin runs as the person.
- **Let plugins drive the browser directly.** The private pipe is the Helper's alone (ADR 0005), so there's one place that checks sites, holds Pauses and writes the History.
- **Let the service connect in.** Opening a port on the person's computer, or a relay that holds their sessions, is more to keep safe than a connection out that the person set up and can unpair.
- **Run a plugin's tools for jobs.** Then a service could reach anything the plugin does, beyond the browser tools whose limits the Helper checks. Jobs stay to Cohelm's own browser tools.

## Consequences

- A plugin can do anything the person's account can on their computer, outside the browser. Only add plugins you trust; the page says so.
- Approval covers the manifest, not the code: changing the plugin's program doesn't ask again. The person updates a plugin by changing its folder themselves.
- A job that's waiting at a Pause when its connection drops is cancelled, and its Pause with it.
- A plugin that quits, or doesn't start, stays off until the person turns it on again.
- Names that look like `plugin…`, even with other letters or marks in them, are kept for plugins; an Agent can't connect under one.
- The pairing token sits in the profile's plugins file, as the person's other secrets for this browser do. The page shows only the host.
- Plugins that need a runtime, like Node, need it installed; Cohelm doesn't bring one.
