# Building a Cohelm plugin

A plugin adds tools for your Agents and does its work in Cohelm, in your own browser, with your sign-ins. It's an MCP server that runs on your computer, in a folder you choose. That folder can be a clone of a private repo of your own: Cohelm never copies, uploads or updates it.

`plugins/sample` in this repo is a complete plugin with no dependencies beyond Node. Copy it to start one.

## What a plugin runs as

A plugin is a program you run, like any other you install. **It isn't sandboxed.** It can do what your account can on this computer. Only add plugins you trust, and look at what one does before you approve it.

Inside the browser, Cohelm holds it to the same limits as an Agent, and one more:

- It works only on the sites its manifest names, and their subdomains.
- It sees only the tabs you share and the background windows Agents work in, and of those only the pages on its sites.
- Its steps can't name files on your computer, like a screenshot's file path or a file to upload.
- Its risky steps, like sending, paying, submitting and deleting, wait at a Pause under its own name, `plugin:<name>`.
- Every step it takes is in the History, under that name.
- It can't call any plugin's tools, its own included.

## The folder

```
my-plugin/
├── cohelm-plugin.json
└── plugin.mjs
```

`cohelm-plugin.json` says what the plugin is:

```json
{
  "name": "my-plugin",
  "version": "0.1.0",
  "command": ["node", "plugin.mjs"],
  "sites": ["mail.example.com"]
}
```

- `name`: lowercase letters, digits and dashes, up to 32 characters. Its tools show up for Agents as `<name>__<tool>`.
- `version`: shown on the Plugins page.
- `command`: what starts it, run in its folder. The first part is a program on your PATH, like `node` or `python3`, or a path inside the folder, like `./bin/my-plugin`.
- `sites`: the hosts it works on, with no scheme or port. Each one covers its subdomains too.

## What Cohelm gives the plugin

Cohelm starts the command and speaks MCP with it over its standard input and output. It lists the plugin's tools and offers them to your Agents. When an Agent calls one, Cohelm calls the plugin.

To do its work, the plugin calls Cohelm's own browser tools, like `new_page`, `take_snapshot`, `click` and `fill`, over MCP's streamable HTTP. Cohelm sets three environment variables:

- `COHELM_MCP_URL`: Cohelm's address on this computer.
- `COHELM_PLUGIN_TOKEN`: the plugin's secret, new each time it starts. Send it as `Authorization: Bearer <token>`.
- `COHELM_PLUGIN_NAME`: its name.

Any MCP client library works, as long as it sends that header. The sample does it with `fetch` in a few lines.

## Adding it

1. Open the Agents list from Cohelm's toolbar button, then **Plugins**.
2. Type the full path of the plugin's folder, and **Add**.
3. Look at its sites and the command it starts with, then **Approve**.

If its manifest changes, it stops within a few seconds and waits for you to approve it again. If its folder goes away, it stops until the folder is back. If it quits or doesn't start, **Try again** starts it again. Changes to its code don't ask again: approval covers what the manifest says. **Turn off** stops it, and **Remove** forgets it, leaving its folder as it is.

## The connect slot

A service you use elsewhere can send a plugin jobs, so it can work in your browser without you installing anything else. You pair it once, and Cohelm connects out to it. Nothing connects in.

1. Get an address and a pairing token from the service. The address is `wss://…`, or `ws://…` only for a service on this computer.
2. On the plugin's card, open **Pair a service**, paste both, and **Pair**.

The card shows whether it's connected. **Unpair** ends it.

Cohelm sends the token as `Authorization: Bearer <token>` when it connects, and then speaks JSON, one message to a text frame:

```json
{"type": "hello", "plugin": "my-plugin", "version": "0.1.0", "sites": ["mail.example.com"]}
```

The service sends a job that names one of Cohelm's browser tools:

```json
{"type": "job", "id": "42", "tool": "take_snapshot", "arguments": {"pageId": 3}}
```

and Cohelm answers with the tool's result, what the page shows:

```json
{"type": "result", "id": "42", "isError": false, "content": [{"type": "text", "text": "…"}]}
```

Jobs run as the plugin's slot, `plugin:<name> via <host>`, so its sites, the Pauses and the History all apply, and you can tell there whether the plugin or the service asked. They run one at a time, at least a second apart, and only while the plugin is on and Cohelm is open. A job can't call a plugin's own tools. If the line drops, Cohelm connects again after a wait that grows to a minute.

Cohelm keeps identifying as plain Chrome, and a plugin works through the same tools as any Agent. Don't build plugins that disguise automation or get around a site's checks.

## Keeping it in a private repo

Keep the plugin in a repo of its own and clone it where you like. Point Cohelm at the clone. Cohelm doesn't need the repo, an account or the internet to run it, and updating the plugin is a `git pull` in that folder. If the pull changes the manifest, Cohelm asks you to approve it again.
