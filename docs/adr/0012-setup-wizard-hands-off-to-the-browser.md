# The Setup wizard hands imports to the browser and opens once

The **Setup wizard** is a page of Cohelm's built-in extension. The **Helper** opens it in a tab the first time it runs with a profile, and notes that in `Cohelm Settings.json` in the profile as soon as it's open, so it never opens on its own again, even if the person closes it straight away. It opens again from the Agents list ("Set up") and from the extension's options.

Its steps, each of which can be skipped, and all of which can be skipped at once:

1. **Bring your things.** "Import bookmarks" opens the browser's own import page (`chrome://settings/importData`). "Import passwords" opens the browser's Password Manager settings, where the person imports a file they exported from Chrome. Cohelm never reads another browser's files itself.
2. **Sign in.** The person adds the sites they'll share with **Agents**, and Cohelm opens each in a tab to sign in. Only `http` and `https` addresses, with no name or password in them.
3. **Where Agents work.** On screen or in the background. The pick is the person's default, kept in the same settings file. Until they pick, nothing is ticked and the Helper's start-up setting (`COHELM_AGENT_MODE`, on screen by default) holds. A pick for one Agent in the Agents list still wins over the default.
4. **Connect an Agent.** The connection details, with Copy buttons, and a line that says an Agent is connected once one the person allowed is connected now.
5. **Pauses.** What stops at a **Pause**: sending, paying, submitting and deleting, and what Allow and Block do.

## Considered options

- **Import Chrome's passwords from its profile directly.** Chrome encrypts them with a key held by the operating system's keychain, so reading them means asking the keychain for Chrome's key. That's the kind of reach Cohelm shouldn't have, and the browser's own import already does it with the person watching.
- **Mark setup done only when the person finishes it.** Then a closed wizard would keep coming back. It opens once, and the Agents list brings it back.
- **A wizard in the Helper's own window.** The Helper has no window of its own (ADR 0006); the extension is where Cohelm's pages live (ADR 0007).

## Consequences

- Imports depend on the browser's own import page. Whether Chromium's importer offers Chrome as a source, and how the password file import behaves, needs a check by hand on a real build on Mac and Windows.
- The sign-in step only opens tabs: whether the person signs in is up to them.
- The import pages are the browser's own, in ordinary tabs. Agents are kept off every page of the browser's own, whichever tab it's in, not only kept from opening one.
- A settings file that's there but can't be read counts as the wizard having opened before, so a damaged file doesn't bring it back. The defaults hold until the person picks again.
- Without the built-in extension the wizard can't open; the Helper stops trying after about a minute.
- The tests turn the first-run opening off, except the wizard's own.
