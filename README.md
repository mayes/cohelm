# Cohelm

Open-source agent browser where you and your AI agents share the same sessions and logins. Connect Claude, ChatGPT or any MCP client, and risky steps pause for your OK by default.

Status: the 0.1 beta for Mac and Windows is being readied. It isn't out yet.

## Install

Download Cohelm from the [Releases page](https://github.com/mayes/cohelm/releases): the `.dmg` for your Mac (`arm64` for Apple silicon, `x64` for Intel), or the `-setup.exe` for Windows. Each download has a `.sha256` file beside it to check it against.

The 0.1 beta isn't signed by Apple or Microsoft yet (ADR 0003), so your computer warns you the first time you open it.

### Mac

1. Open the `.dmg` and drag Cohelm to Applications.
2. Open Cohelm. macOS says it can't check it for malware. Choose **Done**.
3. Open **System Settings**, then **Privacy & Security**. Near the bottom, next to the message about Cohelm, choose **Open Anyway**, and confirm with your password.

You do this once. On macOS 14 and earlier, you can instead Control-click Cohelm in Applications, choose **Open**, then **Open** again.

### Windows

1. Run `Cohelm-<version>-windows-x64-setup.exe`. If your browser warns that it isn't commonly downloaded, choose to keep it.
2. Windows SmartScreen says it protected your PC. Choose **More info**, then **Run anyway**.

Cohelm installs for you alone, with no administrator needed. If Smart App Control is on, Windows blocks unsigned apps with no way past, so Cohelm 0.1 can't run there.

### First start

Cohelm opens a short setup wizard: bring in your bookmarks and passwords if you like, sign in to the sites you use, and choose whether AI apps work in your on-screen tabs or in Background windows. Then point your AI app at `http://127.0.0.1:47600/mcp`, for example:

```
claude mcp add --transport http cohelm http://127.0.0.1:47600/mcp
```

The first time an app calls a tool, Cohelm asks whether to allow it.

License: Apache 2.0 (see `LICENSE`).

## Helper (in progress)

The Helper is a Rust process that starts the browser with a private DevTools pipe (no debugging port, see ADR 0005), serves MCP to your AI apps on this computer only, and lets them work in your open tabs through [Chrome DevTools MCP](https://github.com/ChromeDevTools/chrome-devtools-mcp) (Apache 2.0), with Google's usage statistics and CrUX lookups switched off.

To try it with a Chromium or Chrome build:

```
cd helper
COHELM_BROWSER=/path/to/chromium cargo run -- https://example.com
```

Then point your MCP client at `http://127.0.0.1:47600/mcp`, for example `claude mcp add --transport http cohelm http://127.0.0.1:47600/mcp`. The first time a client calls a tool, Cohelm asks you in a prompt whether to allow it; Cohelm's toolbar button opens the Agents list, where you can disconnect one and copy these details (ADR 0007). Quitting the browser stops the Helper. `COHELM_PROFILE_DIR` (default: a Cohelm folder in your app data), `COHELM_HELPER_ADDR`, `COHELM_EXTENSION_DIR` (the built-in extension, `../extension` in this repo) and `COHELM_DEVTOOLS_MCP` (a local Chrome DevTools MCP script) change the defaults. An installed Cohelm finds all of these inside its own app and logs to `Helper.log` beside the profile (ADR 0006).

When an Agent is about to send, pay, submit or delete, or do something Cohelm can't read such as running a script, Cohelm stops it at a Pause and asks you in a prompt window. Nothing happens until you allow it, and a Pause nobody answers within two minutes is blocked (ADR 0008).

Cohelm looks for a newer release on GitHub shortly after it starts and twice a day after that. When there is one, the toolbar button shows a badge and the Agents list links to the release notes and the download. It never downloads or installs anything itself. `COHELM_UPDATE_FEED` points the check at another feed, and setting it empty turns the check off.
