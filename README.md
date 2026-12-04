<p align="center">
  <img src="docs/readme/hero.svg" alt="cohelm wordmark beside a line drawing of a ship's helm" width="820">
</p>

<h1 align="center">cohelm</h1>

<p align="center">
  An open-source agent browser where you and your AI agents share the same sessions and logins.<br>
  For anyone who wants an MCP client to work in the same browser they use.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/status-early-f59e0b?style=flat-square" alt="Status: early">
  <img src="https://img.shields.io/badge/protocol-MCP-6E56CF?style=flat-square" alt="Protocol: MCP">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-2563EB?style=flat-square" alt="License: Apache 2.0"></a>
</p>

---

## ✦ Highlights

- 🤝 **One set of sessions and logins.** The planned browser keeps a single set of sessions and logins that you and your connected agents both use.
- 🔌 **Any MCP client.** Agents reach the browser over MCP, so any MCP client can work in it alongside you.
- 📖 **Open source.** cohelm is licensed under the Apache License 2.0.
- 🚧 **Early days.** Nothing is built yet. `main` holds this README, its artwork and the license.

## ✦ Architecture

The goal, as the project describes it: one browser whose sessions and logins are shared by the person and by any connected MCP client. This is planned, and no code for it is on `main` yet.

```mermaid
flowchart LR
  Person["You"] --> Browser["cohelm browser (planned)"]
  Agents["AI agents in any MCP client"] -->|"MCP"| Browser
  Browser --> Sessions["Shared sessions and logins"]
  Sessions --> Sites["Websites"]
```

## ✦ Status

Early. There is no code, build or test setup to run yet. The tech stack, getting-started steps and CI will be added here once code lands on `main`.

## ✦ Project map

```text
README.md     # this file
LICENSE       # Apache License 2.0
docs/readme/  # README artwork
```

## ✦ Working on this repo

Changes use Matt Pocock's agent skills, in this order:
`/grill-with-docs` → `/to-spec` → `/to-tickets` → `/implement` → `/code-review` → `/retro`.

## ✦ License

Licensed under the [Apache License 2.0](LICENSE).
