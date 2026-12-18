# Cohelm browser build

Cohelm's browser is [ungoogled-chromium](https://github.com/ungoogled-software/ungoogled-chromium) with a thin Cohelm layer on top. The release it's built on is pinned for each platform in [`ungoogled-chromium.env`](ungoogled-chromium.env). The two can differ for a few days, because the Mac and Windows build repos tag each release separately.

Full builds take hours and run on the project's self-hosted build machines (ADR 0003). Nothing here runs on GitHub's hosted runners except the script tests and the packaging check.

## What Cohelm adds

| Layer | Where | What it does |
| --- | --- | --- |
| Patches | [`patches/series`](patches/series) | Cohelm's own Chromium patches, applied after ungoogled-chromium's. Empty for now, on purpose. |
| GN flags | [`flags.gn`](flags.gn) | Repeats the privacy flags Cohelm relies on, after the platform repo's flags. |
| Packaging | [`packaging/`](packaging) | Makes the Helper the app, with the browser, the built-in extension, Chrome DevTools MCP and Node inside it (ADR 0006). The Helper starts Chromium in Cohelm's own profile folder over a private DevTools pipe (ADR 0005). |

The patch set stays small so each Chromium update is a quick rebase. Anything packaging can do, packaging does. A patch is added only when there's no other way, it makes one change, and its header says why it exists.

### Identity

Cohelm doesn't change the user agent or client hints. Sites see the same strings as stock Chromium of the same version, with no Cohelm name or ID. The Helper's browser test checks this through an Agent, and the release smoke test checks it on each full build.

## Building

```bash
browser/scripts/build-macos.sh build/uc-macos
```

```powershell
browser\scripts\build-windows.ps1 -Work C:\uc
```

Each checks out the platform repo at its pinned tag (`checkout-platform.sh`, which refuses a tag that doesn't carry the pinned ungoogled-chromium release), adds Cohelm's layer (`apply-cohelm.sh`), runs the platform repo's own build, and prints where the browser is. The machine needs what the platform repo's README lists: for [Mac](https://github.com/ungoogled-software/ungoogled-chromium-macos) Xcode and a few Homebrew tools, for [Windows](https://github.com/ungoogled-software/ungoogled-chromium-windows) Visual Studio, Python, 7-Zip and Git, plus the Windows SDK pinned in `ungoogled-chromium.env` with its Debugging Tools. Give each a new folder and about 100 GB of disk.

## Packaging

After the build, make the Mac app and disk image, or the Windows installer, from the browser build and a release build of the Helper:

```bash
browser/packaging/package-macos.sh path/to/Chromium.app helper/target/release/cohelm-helper 0.1.0 dist
```

```powershell
browser/packaging/package-windows.ps1 -Browser path\to\build -Helper helper\target\release\cohelm-helper.exe -Version 0.1.0 -Out dist
```

The Windows script needs Inno Setup 6. Both download Node and Chrome DevTools MCP at the versions pinned in [`packaging/runtime.env`](packaging/runtime.env) and stop if a checksum doesn't match. To check an installed Cohelm, point `COHELM_PACKAGED_HELPER` at its Helper and run `cargo test --release --test packaged` in `helper/`.

## Releasing

[`release.yml`](../.github/workflows/release.yml) builds both platforms on the project's own machines and drafts a GitHub Release with the downloads. It runs only when a maintainer starts it from the Actions tab, and it never tags or publishes: the draft gets its tag when a person publishes it.

### The build machines

Each is a [self-hosted runner](https://docs.github.com/en/actions/hosting-your-own-runners) for this repo with the extra label `cohelm-build`, set up for the platform build above, plus `rustup`, the GitHub CLI (`gh`) and, on Windows, Inno Setup 6. The workflow checks for `gh` and installs the stable Rust toolchain before it starts building.

- Give the runner a user account of its own on the machine, not anyone's everyday account.
- The smoke test opens Cohelm's windows on the screen, so that account is signed in and the runner runs in it: on a Mac with `run.sh` or as its launch agent (`svc.sh install`), on Windows with `run.cmd`, not as a Windows service.
- On Windows, the smoke test installs Cohelm for the runner's account and removes it afterwards. It stops if Cohelm is already installed for that account.
- The job's token reaches only the step that adds the download to the draft, not the hours of build steps that run outside code.
- This repo is public, and a pull request from a fork could ask for a self-hosted runner. Under Settings, Actions, keep **Require approval for all external contributors** on, and keep the runners offline except while a release builds.

### Steps

1. Set the version in `helper/Cargo.toml` (and `Cargo.lock`) and `extension/manifest.json`, and merge that to `main`.
2. Start **Release (draft)** from the Actions tab on `main`, with that version. Untick a platform to build only the other. To add the other platform later, start it again with the same version: it adds to the draft and builds the commit the draft was made from. It stops if the draft already has that platform's download. To build a newer commit, for example after fixing a failed build, delete the draft first.
3. Each build takes hours, then runs the smoke test: attaching to a tab, the site seeing plain Chrome, a Pause on a risky step, the History, and the built-in extension on every start. A build that fails its smoke test adds nothing to the draft.
4. Go through the privacy checklist below on each build, and the checks by hand: opening it past Gatekeeper and SmartScreen, a Pause's notification, and the setup wizard's imports.
5. Read the draft's notes, from [`docs/release-notes.md`](../docs/release-notes.md), and update them. Publish the draft, which tags the commit it was built from.

## Moving to a new release

ungoogled-chromium usually follows a Chromium security release within days. Cohelm aims to follow within a week.

1. Find the new release and the matching tags in [ungoogled-chromium-macos](https://github.com/ungoogled-software/ungoogled-chromium-macos/tags) and [ungoogled-chromium-windows](https://github.com/ungoogled-software/ungoogled-chromium-windows/tags). If one platform has no tag yet, move the other one first.
2. Update the platform's version and tag in `ungoogled-chromium.env` together, in one commit. For Windows, also set `WINDOWS_SDK_VERSION` to the `SDK_VERSION` in that Chromium release's `build/vs_toolchain.py`, and install that SDK, with its Debugging Tools, on the Windows build machine. CI checks the pin matches.
3. For each patch in `patches/series`, check it still applies to the new source: unpack the source with the platform repo, apply upstream's patches, then `patch -p1 --dry-run` each Cohelm patch in order. Refresh any that fail, and drop any the new release made unneeded.
4. Check each flag in `flags.gn` still exists: `gn args out/Default --list --short` lists them. A flag that no longer exists is removed, and the reason goes in the commit.
5. Build both platforms on the build machines, run the release smoke test, and go through the privacy checklist below.

## Privacy checklist

Run on each full build before release. The goal is no traffic Cohelm didn't cause: no telemetry, no crash reports, no Google services.

- [ ] Start Cohelm with a fresh profile and `--log-net-log=netlog.json --net-log-capture-mode=Default`.
- [ ] Leave it idle on the new-tab page for 5 minutes, then quit.
- [ ] Load `netlog.json` in [the NetLog viewer](https://netlog-viewer.appspot.com/) and list every host contacted.
- [ ] Confirm the list is empty, apart from the Helper's update check to `api.github.com`. Anything else blocks the release.
- [ ] Confirm `chrome://crashes` says crash reporting is off.

## Licenses

ungoogled-chromium is BSD-3-Clause, and Chromium is BSD-3-Clause with many third-party licenses. Each build ships Chromium's own `about:credits` page, and the root [`NOTICE`](../NOTICE) names both projects.
