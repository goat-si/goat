# OAuth instant refresh and updater check UX

## Goal

After a person finishes a sign-in in the system browser and comes back to GOAT, the signed-in state is already
there: no manual reload, no "Not signed in" flash, no idle polling. A "Check for updates" always ends in an answer.
Only official sign-in flows are involved (browser OAuth with loopback callback and PKCE, device code, the provider's
own CLI sign-in); nothing reads browser cookies or third-party pages.

## Baseline and audit (observed by reading code at `ef7957215cd`)

- Provider sign-in: `Providers::record_auth_if` published a finished flow (`succeeded`) before `watch_auth` marked the
  old probe stale (`crates/goat2-host-engines/src/providers/auth.rs`), and nothing published again until the re-probe
  ended. Every window showed the old "signed out" row next to the success for as long as the probe ran (seconds for a
  CLI probe). The Settings row (`apps/web/src/providers/ProviderDetail.tsx` `AccountSection`) then showed "Not signed
  in" or "Checking" next to a primary Sign in button.
- MCP server OAuth: the client polled `GET /api/mcp/oauth/status` every 1.5 s while a login was pending
  (`apps/web/src/settings/mcp/mcpOAuthClient.ts`); the host had no push. The browser callback page was unstyled
  English HTML.
- GitHub App device sign-in: the card polled `forge_github_app` status every 2 s
  (`apps/web/src/settings/GithubAppSignInCard.tsx`); no push, no reconcile on window focus.
- Desktop updater: `DesktopUpdates.check()` answered `checked: false` at once while another check ran, so the menu's
  "Check for Updates..." during a background check showed "already checking" and never the result
  (`apps/desktop/src/updates/DesktopUpdates.ts`, `menuUpdateCheck.ts`).
- Mobile reads the same pushed provider auth state (`providerAuth.subscribe`) and resubscribes after its socket
  returns, so the host fix covers it; no mobile code change.

## Decisions

1. A recorded `succeeded` sign-in invalidates the instance's probes under the same lock before publishing: the row
   reads "checking" (auth `unknown`), never the old account or "signed out", until the re-probe lands.
2. New host frame `sign_in_changed { kind: "mcpOAuth" | "githubApp" }` (contracts + generated TS/schema). The MCP
   broker and the GitHub App credentials each keep a `watch` counter bumped on every state change (login started,
   callback ended a pending login, decline, device code shown, finished, expired, cancelled, signed out, refresher
   sign-out). `goat2-host-ws` forwards it to this machine's UI sockets only, never phones or peers. The frame carries
   no server, account or token data; a client re-reads that status. A callback that matches no pending login changes
   nothing and announces nothing. Older clients drop the unknown frame type.
3. Web `apps/web/src/auth/signInReconcile.ts`: one page-wide coordinator. Window `focus` / `visibilitychange` re-read
   only kinds with a pending sign-in (one debounced run, single flight per registration); listeners exist only while
   something is registered and no timer runs while idle. `sign_in_changed` requests the matching kind directly. A
   provider is re-probed on focus only when this window started its sign-in in the last 10 minutes, it is not signed
   in, and no flow runs (a running flow is pushed by the host), at most once per 3 s.
4. Provider account states: waiting in browser (link shown, Open browser again, Copy link with a "Copied" note,
   Cancel), checking (Cancel kept), "Signed in. Loading your account..." (flow succeeded, probe still checking), signed
   in (identity row), did not finish (host reason, Try again), cancelled. A failed or cancelled account change keeps the
   signed-in row.
5. MCP callback page: centered card, light and dark from `prefers-color-scheme`, monochrome mark, copy in the
   browser's language (9 locales, English fallback). It still runs no script; its one inline style is allowed by a
   SHA-256 hash in the CSP, and if that header could not be built it falls back to the strict policy unstyled. There is
   no registered app URL scheme, so the page tells the person to close the tab instead of linking back.
6. Desktop updater: a check asked for while a check runs joins it and gets its result (single flight, one feed call).
   The join covers the feed check only; the automatic download that may follow stays with the caller that started the
   check. The Settings button shows the checking label at once. About shows current -> available version and a
   determinate progress bar inside the Updates row, and "Restart to update" with "Later" when ready (Later hides the
   prompt for this session; the staged update stays).

## Commits (branch on `ef7957215cd`)

- `563b7f16e46` fix(providers): a finished sign-in never publishes the old signed-out row
- `e185847a303` reconcile sign-in state on browser return (web coordinator, provider states, 9 locales)
- `d29e8826bea` overlapping desktop update checks (single flight, About status row)
- `b21d79ea354` feat(mcp-oauth): themed callback page in the browser's language
- `7b91d652c2c` feat(host): push `sign_in_changed` for MCP and GitHub App sign-ins
- `f1ace53d986` fix(settings): keep Cancel while checking; joined checks answer with the feed
- later commits on the branch: About layout, this entry

## Proof (observed)

- RED then green: `cargo test -p goat2-host --test core_behaviour a_finished_browser_sign_in_never_publishes` failed
  on the baseline with `left: Unauthenticated` and passes with decision 1 (39 provider/auth/sign-in tests in that
  suite pass).
- RED then green: `cargo test -p goat2-host --test sign_in_changed_ws` timed out waiting for the frame with the
  forwarding disabled, and passes with it (two local UI sockets both hear `{"type":"sign_in_changed","kind":"mcpOAuth"}`
  after an MCP sign-out over HTTP).
- `goat2-host-mcp` `every_sign_in_state_change_is_announced_and_a_stranger_callback_is_not`, `goat2-host-forge`
  `every_device_flow_step_is_announced_to_watchers`, `goat2-host-ws`
  `callback_page_allows_only_its_own_style_by_hash_and_speaks_the_browser_language` pass.
- Desktop: `node --test src/updates/DesktopUpdates.test.ts` 45/45, including the joined-check tests that failed
  before (`false !== true`, menu showed "Checking for updates") and the join-answers-before-download race.
- `@goat2/client` core test: `sign_in_changed` reaches every watcher; web focused unit run 13 files / 70 tests.
- Light and dark captures of every provider account state and the About update row, from the web app on the fake
  host with a stand-in desktop update bridge.

NOT RUN: a live sign-in against a real provider, MCP server or GitHub in a packaged app; mobile simulator run (no
mobile code changed); Windows and Linux desktop updater runs; full workspace `cargo test` and full CI (left to CI).
