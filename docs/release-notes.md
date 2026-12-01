<!--
Release notes template. The release workflow fills in the {{...}} values and
puts the result on the draft release. Edit the draft before publishing it:
add anything new since the last release, and remove what no longer applies.
-->
Cohelm {{VERSION}} is a beta of the open-source browser where you and your AI apps share the same sessions and logins. Connect Claude, ChatGPT or any MCP client, and risky steps wait for your OK.

## This beta isn't signed

Cohelm {{VERSION}} isn't signed by Apple or Microsoft yet, so your computer warns you the first time you open it. The [install steps](https://github.com/mayes/cohelm#install) show how to open it anyway. Only download Cohelm from this page, and check the download against its `.sha256` file if you want to be sure it's the one built here.

## What's in it

- **Your AI apps, your sessions:** an AI app connects to Cohelm over MCP on this computer and works in the tabs you share with it, signed in as you.
- **On screen or in the background:** the setup wizard asks whether Agents work in your on-screen tabs or in Background windows of their own, and you can change it for each Agent.
- **Pauses:** sending, paying, submitting, deleting and steps Cohelm can't read wait at a Pause until you allow them. One nobody answers in two minutes is blocked.
- **History:** what each Agent did, and how you answered each Pause, kept on this computer only.
- **Local plugins:** add a plugin from a folder on your computer. It works only on its own sites and through the same Pauses. A service you pair can send it jobs through its connect slot.
- **Plain Chrome to sites:** Cohelm sends the same user agent as Chromium of its version, with no Cohelm name.
- **No debugging port:** the Helper talks to the browser over a private pipe that other programs can't reach.
- **Update notices:** Cohelm looks for newer releases here and shows a badge. It never downloads or installs anything itself.

Built on ungoogled-chromium {{MACOS_CHROMIUM}} on Mac and {{WINDOWS_CHROMIUM}} on Windows, with Chrome DevTools MCP {{DEVTOOLS_MCP}}.

## Downloads

- **Mac:** `Cohelm-{{VERSION}}-macos-arm64.dmg` for Apple silicon, `Cohelm-{{VERSION}}-macos-x64.dmg` for Intel, where both are listed below.
- **Windows (64-bit):** `Cohelm-{{VERSION}}-windows-x64-setup.exe`. It installs for you alone and doesn't need an administrator.

## Known limits

- Mac and Windows only.
- Windows blocks Cohelm entirely when Smart App Control is on, as it does for any unsigned app.
- The browser still calls itself Chromium in its menus and About page.
- Pauses read English words only. A page in another language pauses only on steps Cohelm can't read, such as pressing Enter or running a script.
- A button Cohelm doesn't recognize as risky goes through without a Pause, and so does a page that changes in the moment between Cohelm's look and the step. Opening a link, closing a tab and changing a dropdown don't pause.
- The "AI" mark on shared tabs shows only while Cohelm's toolbar button is pinned.
- Each Background window shows in the dock or taskbar as a minimized window.
- Chrome DevTools MCP still hears the titles and addresses of tabs you haven't shared, though no tool shows them to an Agent.
- A plugin is a program you run, and isn't sandboxed. Only add plugins you trust.
