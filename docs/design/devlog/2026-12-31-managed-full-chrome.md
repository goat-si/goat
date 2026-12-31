# Managed browser: full Chrome for Testing

New installs of GOAT's own browser use full Chrome for Testing 157.0.8103.78 instead of `chrome-headless-shell`.
Base: `d72d3a7f713c6236bf3d16dfb49a0f3b35aece1a`.

## Decisions

- Chrome goes to `<root>/chrome-<platform>/<version>/`. The old `<root>/<platform>/<version>/chrome-headless-shell`
  stays in use at the same version, because the AppArmor profile that people installed on Ubuntu names only that binary.
  A newer pinned version still wins over an old shell.
- `GOAT2_MANAGED_CHROME=0` neither downloads nor uses GOAT's own browser. `GOAT2_BROWSER_AUTO_INSTALL=0` still means no
  download and uses a cached one.
- One host at a time installs into a cache root (`.install-lock`). A running browser shares `.use-<version>`, and
  pruning removes only versions older than the pin that nobody shares. It leaves every `chrome-headless-shell` alone,
  because a host from before this change takes no use lock.
- The macOS archives hold five framework links. Links that the archive declares and that lead to something inside it are
  kept. Every other link is refused.

## Evidence

- All six archives were downloaded, hashed and unpacked with the shipped code. The largest unpacks to 442 MiB, below the
  500 MiB limit.
- On Linux x64 a real download installed and rendered a page. The `goat2-host-screen` suite passed with that browser and
  the sandbox off (1,394 passed). With its sandbox on, the browser rendered a page from a path that an AppArmor profile covers.
- Thirteen safeguards were disabled one at a time, and a test failed each time.

## Linux launch failures and the browser command

- A browser that ends before it is ready is diagnosed from the end of its stderr. Agent tabs are refused with
  `browser_blocked_by_apparmor`, `browser_sandbox_unavailable`, `browser_refuses_root` or `browser_needs_libraries`, each
  with its own next step. `ldd` runs only after the loader reported a missing library.
- A browser starts in its private profile folder, and its PATH holds only absolute folders.
- `goat2-host browser status|install|update|remove` manages GOAT's own browser. `update` starts the new Chrome once and
  removes the old `chrome-headless-shell` only when that worked. On a host whose AppArmor profile names only the old
  binary, the old browser stays in use and the command prints the new profile.

## Stopped installs

- The unpacking owns the staging folder and the install lock. A host that stops waiting for an install can no longer
  delete files under the unpacking or let another install start beside it, so an incomplete Chrome is never published.
  The new test failed three times out of three before the change.
- SIGTERM ends the browser that `goat2-host browser status` started, as Ctrl-C does. Before, a signal during the check left
  the browser and its profile in four of four interrupted runs. Afterwards nothing was left in six of six.
- `remove` also deletes unfinished installs of an earlier host (`.install-*`) that are older than an hour.

NOT RUN: installs and launches on macOS, Windows and Linux arm64.
NOT RUN: the Edge sign-in feature switch in a real Edge. Microsoft documents it for WebView2.
