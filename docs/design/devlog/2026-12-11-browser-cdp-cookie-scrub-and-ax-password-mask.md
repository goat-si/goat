# Browser automation: CDP cookie scrub, protected clearStorage origins, AX password length mask

## Goal

Browser automation never hands an agent cookie or credential data from raw CDP payloads, never wipes the
storage of an identity-provider sign-in or payment origin, and never reveals how long a password is through
the accessible names observe() reports.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `c216b865b0` (2026-12-11). Read in code (inferred):

- The agent CDP lease (`apps/desktop/src/preview/automation/AutomationPort.ts`, `CDP_RESULT_SCHEMAS`,
  `CDP_EVENT_SCHEMAS`, `checkCdpParams`) is a closed allowlist of geometry reads, input and page lifecycle
  events. `Network.*`, `Fetch.*` and `Storage.*` (cookie reads and `Storage.clearDataForOrigin` included) are
  refused `method_not_allowed`, and screen cells never get a lease: `apps/desktop/src/screen/ScreenRelay.ts`
  keeps `cdp` events on the desktop.
- The network record behind tab.network / tab.exportHar / tab.analyze
  (`AutomationNetworkRecorder.ts`) copies chosen fields only: header values on a short allowlist, other headers
  by name, no ExtraInfo events, no bodies. The headless log ring (`crates/goat2-host-screen/src/direct_cdp/ops_logs.rs`)
  reads five scalar fields. No current path returns `associatedCookies`, `blockedCookies`, `exemptedCookies`,
  `headersText`, `binaryResponseHeaders` or a Cookie / Authorization value; the recorder test below passed
  before the change.
- Gap 1: `clearStorage` (`AutomationClearStorage.ts`, `direct_cdp/ops_extra.rs` `clear_storage`) ran
  `Storage.clearDataForOrigin` on any HTTP(S) origin, identity-provider sign-in and payment hosts included,
  which would sign the person out there. Routes already leave those hosts alone
  (`AutomationRoutes.ts` `isUntouchableHost`, `screen/tabs/leapfrog_args.rs` `route_host_blocked`).
- Gap 2: `ObservationDraftBuilder.ts` emits AX names. Chromium writes one mask glyph per character of a hidden
  password value into a name computed from the field (a field labelled by itself, a group labelled by it, a
  button described by it), so `Password •••••••••••••` told the password's length. The typed-value check only
  drops names holding raw values.
- The headless observe script (`direct_cdp/js/observe.js`) names fields from label text content, never from AX
  or input values, so it has no such leak.

## Decisions

- clearStorage refuses `blocked_host` on an identity-provider or payment origin or a parent domain of one, with
  the same rule set routes use. The host refuses first with its own message and next step
  (`screen/tabs/blocked_host.rs` `protected_storage_refusal`, from the tab's last known URL); the desktop and the
  headless browser check the live origin again, so a page that moved since is still refused. The generic
  `blocked_host` next step now covers both causes. Sibling subdomains of an identity provider (a page on
  `www.google.com`) are outside the rule set, as for routes.
- Raw CDP Network payloads pass `cdpPayloadScrub.ts` before the network record reads them: cookie and raw
  header fields replaced whole, Cookie / Set-Cookie / Authorization / Proxy-Authorization values replaced at any
  key, depth limit 6 (objects below it replaced), cycle safe, a 50,000-value budget, input never modified. It is a
  boundary guard for the one reader that keeps whole Network events; the route keeper's `Fetch.requestPaused`
  headers go back to Chromium and are not scrubbed. The headless log ring copies five scalars and was left as is.
- Every run of two or more mask glyphs (U+2022, U+2219, U+25A0, U+25CF, U+25E6) in an emitted name becomes
  `MASKED_VALUE` (eight bullets), so every password length reads the same. A single bullet stays (separators
  such as "News • Sports"). Masking is a pure O(n) pass over names already in hand: observe() gets the AX tree
  in one call per frame, so there is no per-field CDP fan-out to bound with a concurrency or candidate cap. A
  failed AX read already fails closed (main frame: observe refused; child frame: names from attributes only).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p0-browser-cdp-cookie-scrub-ax-pw-mask` | browser P0 hardening thread | this entry | see PR (2026-12-11) |

## Verification Proofs

Observed on the branch, Linux lane machine:

- RED before the fix (baseline code, new tests): `BrowserCdpCookieScrubAxPasswordMask.test.ts` clearStorage
  on `https://accounts.google.com/signin` returned `dispatched`; observe names read `Password •••` for a
  three-character password. `cargo test -p goat2-host-screen --lib clear_storage_on_identity_provider` returned
  `"sent"` (the desktop got the clear).
- GREEN after: those tests, `cdpPayloadScrub.test.ts` and `identity_provider_and_payment_origins_keep_their_storage` pass.
- `node --test` on `src/preview/automation` and `src/screen`: 335 pass, 0 fail. Desktop `pnpm test`: 1522 pass,
  5 fail in `src/updates/applyVerifiedUpdate.test.ts` (swap helper), the same 5 on the baseline tree.
- `cargo test -p goat2-host-screen`: 513 pass, 45 fail; the same 45 fail on the baseline tree (511 pass). All 45
  launch a real headless Chromium, which exits before it is ready on this machine.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`, `cargo fmt --check`, `pnpm -r typecheck`,
  `pnpm check:ratchets`, `pnpm check:parity`: pass.
- Independent review (gpt-6.1-terra, high) of `58cdac2684`: PASS, 0 P0/P1. Its P2 on the scrub budget is fixed
  forward in the next commit: once the budget is spent the rest of a wide array or object collapses into one
  marker, and the recorder skips Network events it does not record before any scrub work.

NOT RUN: the 45 real-browser `goat2-host-screen` tests (Chromium cannot start on this machine); macOS and
Windows runs; a live Chromium check that the AX name of a password field labelled by itself carries one glyph
per character on each OS (the tests use a synthetic AX tree).

## Open Gaps

1. Run the real-browser `direct_cdp` suite on a machine where headless Chromium starts, to cover the headless
   clearStorage refusal end to end.
2. Identity-provider sibling subdomains (shared parent-domain cookies) stay clearable, as they stay routable;
   widening both needs a registrable-domain rule.
3. Review P2, open by choice: a one-character password still shows as a single glyph in a name computed from
   the field, since single bullets stay to keep separators such as "News • Sports" intact. Closing it needs
   the glyph tied to a password field (labelledby / describedby resolution) instead of a text rule.
