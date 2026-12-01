# Cohelm

An open-source browser that a person and their AI agents use together, sharing the same sessions and logins.

## Language

**Base browser**:
The existing open-source browser Cohelm is built on (ungoogled-chromium), which Cohelm patches and packages rather than replaces.
_Avoid_: upstream (ambiguous with Chromium itself), engine

**Agent**:
An AI that acts in the browser on a person's behalf, either through the built-in chat panel or an outside MCP client.
_Avoid_: bot, assistant

**Risky step**:
An action that sends, pays, submits or deletes, and so pauses for the person's OK by default.
_Avoid_: dangerous action, sensitive action

**Helper**:
Cohelm's Rust process that starts the **Base browser** over a private DevTools pipe and connects **Agents** to it, holding the **Pause** and the injection guard.
_Avoid_: daemon, sidecar, backend

**Side panel**:
The chat panel built into the browser window, where a person talks to an **Agent** and answers a **Pause**.
_Avoid_: sidebar, chat window

**Pause**:
The hold Cohelm puts on a **Risky step** until the person allows or blocks it.
_Avoid_: approval prompt, confirmation

**History**:
What each **Agent** did and how the person answered each **Pause**, kept on this computer only, for the person to read and clear.
_Avoid_: log, audit trail

**Background window**:
A minimized Cohelm window on the person's same sessions where an **Agent** works out of sight until the person brings it up. Each **Agent** works on screen or in Background windows, as the person picks for it; a setting holds the default.
_Avoid_: headless browser, hidden tab

**Setup wizard**:
The first-run steps where the person imports from Chrome, signs in to sites, picks on-screen or background as the default, connects their first **Agent** and learns about the **Pause**.
_Avoid_: onboarding, first-run flow

**Shared tab**:
A tab an **Agent** may see and work in: one the person shared from Cohelm's toolbar button, one an **Agent** opened, or, when the person picks it, every tab they haven't kept back.
_Avoid_: attached tab, exposed tab

**Take over**:
What the person does to a **Shared tab** to work in it alone; **Agents** wait until they **hand it back**, as it then stands.
_Avoid_: pause the agent, grab control

**Plugin**:
An MCP server on the person's own computer, in a folder they point Cohelm at, that adds tools for **Agents** and uses Cohelm's browser tools on the sites its manifest names. It does nothing until the person approves its manifest, and every step it takes goes through the **Pause** and into the **History** under its own name.
_Avoid_: extension, add-on, skill

**Connect slot**:
A **Plugin**'s outbound link to a service the person uses: Cohelm connects out to the address they set, pairs with the token the service gave them, and runs the jobs that come back one at a time, as the **Plugin**.
_Avoid_: tunnel, webhook, remote control
