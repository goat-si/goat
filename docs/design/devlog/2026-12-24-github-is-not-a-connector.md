# GitHub is not an app to connect

## Goal

GitHub is built into GOAT and is signed in to under Settings > Source Control. App Connections (Connect apps on the phones)
lists only what a person still has to connect. It never shows GitHub next to Slack, Notion or Linear.

## Baseline & Audit Evidence

Baseline: `origin/goat2` 6e566d5b856, 2026-12-24.

Observed in the code at the baseline:

- `crates/goat2-host-connectors/src/catalog.rs:16-38` listed a `github` starter entry that no one could install.
  `install_from_catalog_human("github")` answers `NotInstallable`.
- `crates/goat2-host-ws/src/connectors_http.rs:394-401` added a `github` channel to every snapshot. To fill in its
  connected flag it asked the forge for its providers, with a limit of 1.5 s.
- `goat2-client-core`, the web hub, iOS and Android each listed it. Android also drew a fixed GitHub card under
  Built-in integrations, and its settings search sent "github" to Connectors.

How GitHub gets its credential (read from the code, `crates/goat2-host-forge/src/forge/cli_credentials.rs:1-12` and
`docs/design/forge-github-app.md`): the credential GOAT stores for the host, which includes a GitHub App sign-in, then
`GH_TOKEN` or `GITHUB_TOKEN`, then `gh auth token`. None of this reads the connector registry, so no connector step was
ever needed. No prompt, tool or guide told anyone to install a GitHub connector.

## Decisions

- The `github` ID stays known to the host as a reserved entry that is never listed. The MCP gateway keeps treating a server
  of that name as managed, and an older client that asks to install it still gets `builtin_integration_not_installable`.
- The snapshot no longer carries a `github` channel, and no longer waits for the forge.
- Every client drops the entry as well, because older computers still send it. The filter looks at the channel platform only.
  An MCP server that a person named `github` stays an app of its own and is counted.
- The GitHub icon, the pull request and webhook triggers, and the Source Control pages are unchanged.
- The `connector.list` and `connector.install` tool descriptions say where GitHub sign-in is.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/remove-duplicate-github-connector` | Host, client core, web, iOS, Android | See the pull request |

## Verification Proofs

The new tests failed on the baseline and pass on the branch: host connectors, connectors HTTP, the shared Connect Apps
cases, web unit, iOS and Android. The counts are in the pull request.

NOT RUN: a phone paired to a live host. The build machine has no iOS or Android Rust targets, so the phone pictures are
headless renders of an older computer's answer read by the app's own parser.

## Open Gaps

- An Android app from before this change draws its fixed GitHub card. Next to a newer host it reads "Not connected", because
  the host no longer sends that flag. Updating the app removes the card.
- Signing in to GOAT with a GitHub account identifies the person only. It gives GOAT no access to repositories. Someone
  without `gh` signs in once under Source Control, and only when the build has a GitHub App client ID.
