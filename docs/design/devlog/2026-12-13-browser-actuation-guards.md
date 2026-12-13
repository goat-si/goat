# Browser actuation guards: plain agent URLs, tier A origins, auth walls, CDP deny list, AX mask, state order

## Goal

PRD Part 4-2 sections 2.1, 2.2, 2.3 and 2.7, limited to checks that run on the path every agent tab call takes.
An agent can no longer load an obfuscated or foreign-scheme address. It cannot drive extension stores or password
vaults, and it cannot act on sign-in, bot-challenge or payment pages; those refusals carry `needsHuman`. The
Chrome extension refuses three more CDP methods, a password mask never tells its length, and the observe text
puts control state before the name.

## Baseline and audit

Baseline `origin/goat2` at `6b22610466`. Two A-Gate review rounds (C4 security) read the first plan. Findings
that shaped this slice:

- A pure TS ceiling, origin-tier table, 61-domain CDP table, auth-wall classifier and connector guard in
  `packages/browser-core` had no caller. `scripts/audit-unwired-seams.ts` listed nine new orphan exports, so
  they were removed. The host tab dispatcher (`crates/goat2-host-screen/src/screen/tabs.rs` `call_impl`) is the
  one entry point the desktop, headless and Chrome engines share, and the new checks live there.
- `direct_cdp` uses the Fetch domain as its per-request egress guard, so Fetch is not torn down there. The
  desktop route keeper (`apps/desktop/src/preview/automation/AutomationRoutes.ts`) already drains held
  requests through the egress check and then sends `Fetch.disable` when a cell ends. If that cannot land,
  `mustClear` keeps letting requests go through egress and the clear is retried. No change was needed.
- A deny list by CDP domain would break the host's own calls through the extension (`Target.*`,
  `Network.getCookies`, `Storage.clearDataForOrigin`). The desktop agent lease is already a closed per-method
  allowlist (`AutomationPort.ts`). The extension therefore gains deny entries only for methods the host never sends.
- `goat2_host_secrets::blocked_hosts` already holds the immutable identity-provider and payment rules and
  documents that browser automation must never act on them. Secret fills and passkeys enforced the rules, but
  tab input did not.

## Decisions

- `screen/tabs/agent_url.rs` checks the URL of every open, navigate and fetch call against its raw text.
  Accepted forms are http(s), a scheme-less `host:port` or `host/path` (the desktop adds the scheme),
  `about:blank` and the local preview scheme. Refused forms are userinfo, percent-encoded or backslashed hosts,
  leading, trailing or empty dot labels, IPv4 that is not four decimal numbers, IPv6 zone ids, IDNA failures,
  full-width look-alikes, and any ASCII host the `url` parser changes beyond case. These calls get
  `restricted_url` with `nothingSent: true`.
- Tier A: extension stores and password-manager web vaults (a host list with path prefixes) are refused as
  targets. A tab whose last reported page is one takes only close or a navigation elsewhere. Agent-opened
  incognito profiles stay allowed: they are the agent's own throwaway profile, and the clearStorage refusal
  recommends them for signed-out tests.
- `screen/tabs/auth_wall.rs` treats two kinds of page as auth walls, with code `auth_wall`. The first is a
  sign-in page under the immutable identity-provider rules (tier B), or an OAuth/OIDC authorization request
  (`response_type` plus `client_id`), SAML exchange or AD FS path on any host. The second is a bot challenge
  found by its address (`challenges.cloudflare.com`, `/cdn-cgi/challenge-platform/`, `__cf_chl_` query
  keys, Google `/sorry/` and `/recaptcha/`, hCaptcha, DataDome, Arkose). A payment page under the immutable
  payment rules (tier C) gets `read_only_origin`. On these pages, click, right click, type, press, set value,
  select, drag and upload are refused with `needsHuman: true`. Observe, read, wait, navigate, back and close
  stay allowed. Replies on these pages carry an `authWall` note, which is dropped first when a reply would exceed
  the cell's return limit. Login forms on ordinary sites are not walls, so the vault fills stay reachable.
  Challenge frames embedded in a page are not walls either, because invisible widgets would false-positive.
- The chrome extension's `isForbiddenCdpMethod` also refuses `Debugger.*`,
  `Page.addScriptToEvaluateOnNewDocument`, and `Input.dispatchDragEvent` carrying `data.files` or a
  `text/uri-list` item. This matches the desktop lease schema.
- `packages/browser-core` `maskPasswordBullets` masks in one pass without a stateful global regex. Every run
  becomes `PASSWORD_VALUE_MASK` (eight U+2022). The desktop observation builder now calls it instead of its own
  copy; the output is unchanged.
- `render_element_body` writes `role [states] "name" ...`. Cutting a long name can no longer hide
  `[disabled]` or `[checked]`.

## Limits

- Tier A, auth-wall and read-only checks read the page the browser last reported for the tab. Navigation,
  observe and status replies update it. A click that navigates without reporting its URL leaves the old page
  until the next observe. A wrong refusal clears after one observe, and a missed one is caught by the next observe.
- Deferred, each needing an owner decision:
  - an `actuation_allowed_urls` allowlist, which needs a HostSettings field applied by host-core UpdateSettings
    plus relay capability negotiation for older desktops;
  - `connector_before_browser`, which needs connector coverage from the host-core MCP store and host-issued
    bypass grants;
  - tier D per-action approval, which needs a host-backed ledger and a person-approval surface;
  - bank, tax and government read-only lists.

## Verification

- `cargo test -p goat2-host-screen --lib`: 648 passed. Two failures sit in code this change does not touch:
  `upload_guard::...resolve_thread_upload_roots_allows_workspace_scratch...` fails on this machine's temp-dir
  layout and `pdf_text::bounds_tests::pages_that_share_one_large_contents_array...` is a work-budget timing
  test that passed when rerun alone.
- RED then GREEN: `agent_url_and_auth_wall_refusals_send_nothing_and_observe_notes_the_wall` failed with the
  dispatcher wiring removed (all five bad URLs opened, all three inputs acted on the sign-in page) and passes
  with it. The extension test failed on the base `debugger.ts` and passes now.
  `render_element_body_places_state_tokens_before_element_label_for_truncation_safety` failed on the base
  order and passes now.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`, `cargo fmt`, `cargo test -p
  goat2-host-skills`, `pnpm --filter @goat2/browser-core test`/`typecheck`, `pnpm --filter
  @goat2/chrome-extension test`/`typecheck`, the desktop observation tests, `pnpm --filter @goat2/desktop typecheck`,
  `pnpm lint:oxlint` on the touched files, and `pnpm check:ratchets` (unwired seams included) all passed.
- NOT RUN: the full desktop `node --test` suite and the Chrome extension e2e. The workspace-wide cargo test
  runs in CI.
