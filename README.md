# cohelm

An open-source agent browser where you and your AI agents share the same sessions and logins, for anyone who wants an MCP client to work in the same browser they use.

![Status](https://img.shields.io/badge/status-early-orange)
![MCP](https://img.shields.io/badge/protocol-MCP-6E56CF)
![License](https://img.shields.io/badge/license-Apache--2.0-blue)

## At a glance

The goal, as the project describes it: one browser whose sessions and logins are shared by the person and by any connected MCP client. This is planned; no code for it is on `main` yet.

```mermaid
flowchart LR
  Person["You"] --> Browser["cohelm browser (planned)"]
  Agents["AI agents in any MCP client"] -->|"MCP"| Browser
  Browser --> Sessions["Shared sessions and logins"]
  Sessions --> Sites["Websites"]
```

## Status

Early. The `main` branch holds this README and the license; there is no code, build or test setup to run yet. Tech stack, getting-started steps and CI will be added here once code lands on `main`.

## Project structure

```text
README.md   # this file
LICENSE     # Apache License 2.0
```

## Working on this repo

Changes use Matt Pocock's agent skills, in this order: grill-with-docs → to-spec → to-tickets → implement → code-review → retro.

## License

Licensed under the [Apache License 2.0](LICENSE).
