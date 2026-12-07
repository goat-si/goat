## Summary

On Settings > Source Control with another machine selected, the page used to show only two notices: "Git CLI detection runs directly on {target}" and "GitHub App sign-in is kept on each machine. Open Settings on {target} to sign in there." With this change the home window checks that machine's git and forge CLIs and runs its GitHub App device sign-in. That machine runs the flow and keeps the token. The home window shows the states, the account, and the user code and verification URL GitHub shows a person, and opens the URL in the home browser. The personal-token row is untouched; that is the forge desk's slice.

- **Contracts:** `forge_github_app` gains a closed optional `machine`. `forge_providers` already had one for a thread's panel read; with `machine` and no `threadId` it is now a settings frame. Adds `host_status.remoteSourceControl`, and the TS and schema are regenerated.
- **Capability `ui_remote_settings.source_control/1`:** the home host sends these frames only to an owner that advertises it. Older owners get `remote_outdated` before anything is sent.
- **Trust and routing:** same pattern as #4369 and #4375: `PeerRpcBody::UiSettings`, `ManageSettings`, a closed allowlist, and never two hops. Workers, voters and phones are refused. Starting, cancelling or ending a GitHub sign-in also needs `ControlThreads` on the owner, the same trust as starting a thread there and as provider sign-in; status reads stay at `ManageSettings`.
  - A probe that names a thread or folder is refused, both at home and on the owner.
  - Phone frames are `LocalUiOnly`. A thread's forge check on another machine stays a panel read.
- **Owner side:** `forge_providers` runs as the owner's own probe, with no thread or folder from the sender. `forge_github_app` runs the device flow and stores the token in the owner's credential store. Every reply string passes the peer secret filter. `forge_github_app` request keys are scoped per sending machine.
- **Web:** `remoteSourceControl` client gate and capability. The page and the GitHub App card target the selected machine, and the card is keyed per machine.

## Verification

- `cargo test -p goat2-host --test remote_source_control`: 4 passed, two hosts over loopback Pen 2. Mac B has a GitHub App pointed at a loopback fake GitHub, and a forge service whose gh is signed in as an account Mac A lacks.
  - Sign-in: status, then start (the reply carries the user code and no device code). The sign-in completes on Mac B, Mac B itself reports signed in, then sign-out works.
  - Credentials: no token, refresh token or device code appears in any reply or in any file of Mac A's data dir.
  - CLI check: Mac B's gh account shows from Mac A; a probe that names a folder is refused.
  - Trust: workers, voters and phones are refused, and the frames are `LocalUiOnly` on a phone socket. A full peer without `ControlThreads` reads the status but cannot start, cancel or sign out.
  - An owner without the capability answers `remote_outdated`.
- `cargo test -p goat2-host --test forge_wiring github_app`, `remote_skills_mcp`, `remote_settings`, `remote_storage`, `remote_settings_mcp`, `admission`: pass.
- `cargo test -p goat2-host-peer --lib` (43), `-p goat2-host-ws --lib` (264), `-p goat2-host-core --lib remote_settings` (9), `-p goat2-contracts` (drift clean): pass.
- `cargo clippy -p goat2-host-core -p goat2-host-ws -p goat2-host-peer -p goat2-contracts -p goat2-host-ports -p goat2-host --all-targets -- -D warnings`: clean.
- `apps/web`: `SourceControlRemote.test.tsx` 2 passed, both red on base. `SettingsScope.pages`, `GithubAppSignInCard` and `SourceControlSettingsPage` tests pass. `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- **Local Terra xhigh review:**
  - Round 1, P1: GitHub sign-in actions needed only `ManageSettings`. Fixed by also requiring `ControlThreads`.
  - Round 2: APPROVE.

NOT RUN: a live two-machine run in the packaged app; the full workspace suite.
