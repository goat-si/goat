# `@goat2/browser-helper` Stdio NDJSON Protocol (v1)

`@goat2/browser-helper` runs a headless Playwright/Chromium browser behind a line-delimited JSON (NDJSON) stdio transport for `goat2-host`.

## Framing and Stdio Ownership

- **Transport**: UTF-8 NDJSON over `stdin` (host -> helper) and `stdout` (helper -> host).
- **Line delimiter**: Strictly byte `0x0a` (`\n`). A single trailing `0x0d` (`\r`) before `0x0a` is stripped. Unicode line separators (`U+2028`, `U+2029`) are preserved verbatim inside JSON strings (never split via `readline`).
- **Frame size limit**: `8 MiB` (`8 * 1024 * 1024` bytes) per incoming line. Oversized lines are discarded until the next `0x0a` and logged to `stderr`. Malformed UTF-8 or invalid JSON lines are dropped with a `stderr` diagnostic.
- **Stdout exclusivity**: `installStdioGuards()` deletes `ELECTRON_RUN_AS_NODE`, reserves the original `process.stdout.write` exclusively for protocol frames, and redirects all other `process.stdout.write` and `console.*` output to `process.stderr`.
- **Concurrency cap**: Up to `64` requests may execute concurrently. Additional requests receive an immediate `{ error: { code: "busy", ... } }` response. Duplicate in-flight `id`s receive `{ error: { code: "bad_request", ... } }`.

## Envelopes

### Request (stdin)

Closed object; unknown keys are rejected with `bad_request`.

```json
{
  "id": 1,
  "method": "initialize" | "probe" | "tab_request" | "cancel" | "shutdown",
  "params": { ... }
}
```

- `id`: Safe non-negative integer (`0 <= id <= Number.MAX_SAFE_INTEGER`). Required for all methods except `cancel`, which may be sent as an id-less notification (no `stdout` reply) or with a numeric `id`.
- `method`: One of the five protocol methods below.
- `params`: Optional JSON object (required for `cancel`).

### Response (stdout)

Success:

```json
{
  "id": 1,
  "result": { ... }
}
```

Error:

```json
{
  "id": 1,
  "error": {
    "code": "bad_request" | "unsupported" | "version_unsupported" | "busy" | "unavailable" | "browser_not_installed" | "internal",
    "message": "Human-readable summary",
    "installHint": "Optional actionable installation hint"
  }
}
```

## Methods

### `initialize`

Configures optional runtime limits and returns the helper epoch and browser discovery status without launching Chromium.

Request `params` (all optional):
- `protocol?: number` — Must be `1` if supplied (otherwise `version_unsupported`).
- `executablePath?: string` — Optional explicit browser executable override.
- `maxTabsPerThread?: number` — Cap per thread (default `8`).
- `maxTabsTotal?: number` — Global cap across all threads (default `32`).
- `idleTimeoutMs?: number` — Idle tab/browser reap timeout in ms (default `1800000`, 30 minutes).
- `allowedUploadRoots?: string[]` — Optional array of absolute directory paths authorized as default roots for `upload` ops. Must be an array of strings when supplied (otherwise `bad_request`). Defaults to `[]` (fail-closed: uploads are refused until authorized roots are configured).

Response `result`:
```json
{
  "protocol": 1,
  "epoch": "<32-char lowercase hex>",
  "browserAvailable": true,
  "capabilities": ["headless_browser"],
  "browser": {
    "available": true,
    "executablePath": "/path/to/chrome",
    "source": "playwright"
  }
}
```
When no browser is found, `browser` is:
```json
{
  "available": false,
  "errorCode": "browser_not_installed",
  "message": "No Chromium or Google Chrome executable was found on this host.",
  "installHint": "Install Chromium with `npx playwright install chromium` or install Google Chrome/Chromium, or set GOAT2_BROWSER_HELPER_EXECUTABLE."
}
```

### `probe`

Checks browser availability and runtime stats without launching Chromium.

Request `params` (optional):
- `executablePath?: string`

Response `result`:
```json
{
  "protocol": 1,
  "browserAvailable": true,
  "available": true,
  "executablePath": "/path/to/chrome",
  "source": "playwright",
  "openTabs": 0,
  "browserRunning": false
}
```
When unavailable, `available` is `false` and `errorCode`, `message`, and `installHint` are populated.

### `tab_request`

Executes one `ScreenTabRequest` (all 29 ops from `crates/goat2-contracts/src/screen_relay.rs`) for a thread.

Request `params`:
- `id: string` (or `requestId: string`) — Idempotency / ledger request id (e.g. `<epoch>.host<start>-<attach>:<seq>`).
- `threadKey: string` — Scoped thread identifier (`<environmentId>:<threadId>`). Every tab is strictly isolated to its `threadKey` in its own `BrowserContext`.
- `budgetMs?: number` — Remaining cell budget in milliseconds.
- `deadlineAtMs?: number` — Host wall-clock deadline (Unix ms). Combined monotonically on arrival (`min(budgetMs, max(0, deadlineAtMs - wallNow))`).
- `allowedUploadRoots?: string[]` — Optional per-request array of absolute directory paths authorized for `upload` ops. Must be an array of strings when supplied (otherwise `bad_request`). When provided, overrides the `initialize` default for that request (including `[]` to refuse uploads); when omitted, falls back to the `initialize` default (`[]`).
- `request: object` — Tagged by `op`:
  `open`, `close`, `navigate`, `history`, `observe`, `logs`, `receipt`, `click`, `hover`, `type_text`, `press_key`, `scroll`, `set_value`, `drag`, `select_text`, `verify_state`, `screenshot`, `list_tabs`, `select_tab`, `claim`, `keep`, `reload`, `status`, `read_page`, `select`, `wait_for`, `evaluate`, `dialog`, `upload`.

Response `result`:
```json
{
  "outcome": {
    "kind": "ok",
    "tabRef": { "threadId": "env:t1", "tabId": "tab-1", "generation": 1 },
    "value": { ... },
    "receipt": { "kind": "dispatched", "requestId": "..." }
  }
}
```
- `outcome` strictly conforms to `goat2_contracts::screen_relay::ScreenTabOutcome` (`deny_unknown_fields`):
  - `ok`: `tabRef?`, `value?` (never JSON `null`; omitted when absent), `truncated?`, `receipt?`
  - `refused`: `reason` (e.g. `params_not_allowed` for blocked navigation URLs or unauthorized upload paths, `redaction_refused` when capture-time screenshot redaction fails or cannot verify masks), `receipt?`
  - `unknown`: `reason` (`lost_channel` | `not_in_ledger` | `epoch_changed`)
- When `outcome` is `{ kind: "refused", reason: "browser_not_installed" }`, `result.detail` may carry `{ message, installHint }`.

Popups (Electron parity, `apps/desktop/src/preview/PopupLifecycle.ts`): a page popup (`window.open`,
`<a target="_blank">`) opened from a thread's tab becomes a tab of that thread with `tabId`
`<openerTabId>:popup:<n>`. Each top-level opener numbers its popups from 1 and never reuses a number; a popup opened by
a popup counts against the same top-level opener. `list_tabs` returns popups with `isPopup: true`, `openerTabId` and
`adopted`, and their URLs without credentials, query or fragment. `select_tab` by `tabId` or URL marks a popup
adopted and returns its `tabRef`. Any other op name, including the removed `list_popups` and `adopt_popup`, is
refused with `unsupported_op`.

### `cancel`

Aborts an in-flight or queued request immediately without waiting for `maxInFlight` slot availability or being blocked by `shutdown`.

Notification (no top-level `id`, emits **no** `stdout` response; used by `goat2-host` on run cancellation or timeout):

```json
{
  "method": "cancel",
  "params": { "wireId": 7, "requestId": "<epoch>.host...-1:3" }
}
```

Request (optional numeric `id`, replies `{ "id": <id>, "result": { "ok": true, "cancelled": <boolean> } }`):

- `params` is a closed JSON object with `wireId?: number` (non-negative safe integer), `requestId?: string` (non-empty string, `<= 128` chars), and `threadKey?: string` (optional thread scope for `requestId`-only cancels, `<= 128` chars); at least one of `wireId` or `requestId` must be present. When `wireId` is supplied, cancellation targets strictly that exact wire request's `AbortController` without matching other threads sharing a `requestId`.
- Invalid notifications are ignored with a `stderr` diagnostic; invalid requests with a numeric `id` return `bad_request`.
- Semantics:
  - Interrupted before any side effect starts (e.g. queued behind another tab op, `wait_for`, or read-only ops) -> `{ "kind": "refused", "reason": "expired" }` (does not latch `unknownEffect`).
  - Interrupted after a side effect has started (mid-navigation, mid-`evaluate` triggering `Runtime.terminateExecution`, mid-multi-step mutation, mid-`fill_*`, or mid-`open` `goto` triggering `Page.stopLoading` + closing the half-opened tab) -> `{ "kind": "unknown", "reason": "lost_channel" }`, latching `unknownEffect` and recording `{ "kind": "unknown", "reason": "lost_channel" }` in the receipt ledger.

### `shutdown`

Gracefully stops accepting new requests, closes all tabs and the headless Chromium browser, and replies `{ "ok": true }`. `stdin` EOF triggers the same cleanup after draining in-flight requests.

## Security Hardening & Invariants

### Secret Fill (`fill_secret` / `fill_login` / `fill_card`) & Delivery Fence

The host does not route these ops to the helper today (`crates/goat2-host-screen/src/screen/browser_helper/fallback.rs` answers `unsupported_op` before a secret value leaves the host). When a helper does receive one, it holds these invariants (`src/tabSecretFill.ts`, `src/tabGuards.ts`, `src/deliverySession.ts`; tests in `test/secretFillP0.test.ts`):

- **Typed arguments only.** The in-page fill functions are static source run with CDP `Runtime.callFunctionOn` on the target element (a `ref`) or the document (a `selector`, or no target). The expected origin, the values and the selector travel only as call `arguments`; no request value is ever written into script text, and no fill uses `evaluateExpression`. A page without CDP refuses `unsupported_op`.
- **Origin gate.** A fill and an `evaluate` on the same `(thread, origin)` run one at a time. Inside the gate the fill checks the deadline, the live origin and the evaluate taint again after every await, and the in-page function checks the frame origin once more before it sets a field.
- **History-bound fence.** The post-fill fence records the main-frame `loaderId` and navigation history entry id before and after the fill. Same-document `#hash` and `pushState` keep it; a reload, or going back or forward to a filled entry, engages it again; a new history entry clears it. It fails closed (the tab stays fenced until it closes, and same-origin sibling tabs of the thread too) when either document could not be identified, the main frame committed another document during the fill, or the fill's outcome is uncertain.
- **Delivery fence.** The secret, password, card number and CVC a fill writes join the thread's delivery fence, which outlives the thread's tabs and contexts. Every `ok` reply except `screenshot` and `live_frame` is admitted before it is recorded or sent: a reply that, joined to the last 4096 characters already sent, contains a fenced value, or whose tokens would complete a fenced value together with tokens sent earlier, is refused `redaction_refused` for a read and answered `{ "kind": "unknown", "reason": "lost_channel" }` for an effecting op. A cap hit answers `redaction_history_lost` for that thread from then on.
- **Refusals and uncertainty.** Every refusal before the page is touched (`expired`, `params_not_allowed`, `origin_mismatch`, `redaction_refused`, `redaction_history_lost`, `unsupported_op`) is one the host treats as nothing typed, so it keeps a one-use secret ref. A throw after a field was touched, a failed CDP call or a deadline during the call answers `{ "kind": "unknown", "reason": "lost_channel" }`.

### Upload Path Containment (Fail-Closed)

- Every `upload` op validates all requested file paths against the active `allowedUploadRoots` (`tab_request.params.allowedUploadRoots ?? initialize.params.allowedUploadRoots`, defaulting to `[]`).
- Validation **fails closed** with `{ kind: "refused", reason: "params_not_allowed" }` whenever `allowedUploadRoots` is omitted or empty, no valid existing absolute directories remain after normalization, a path is relative or contains `..` traversal segments or control characters, more than `16` files or paths over `4096` characters are supplied, or any file falls outside every authorized root.
- Every path component below the canonicalized root is walked with `lstat` to reject intermediate and leaf symlinks, and the leaf is opened with `O_RDONLY | O_NOFOLLOW | O_NONBLOCK` and checked via `fstat` (regular file) and final `realpath` containment before passing canonicalized paths to Chromium.

### Network Egress Policy & Loopback SOCKS5 Policy Proxy

- Navigation URLs (`open`, `navigate`) are validated before browser launch or dispatch: only `about:blank`, `data:`, and `http:`/`https:` URLs whose host satisfies egress policy are permitted. Disallowed schemes (`file:`, `javascript:`, `chrome:`), cloud metadata hostnames (`metadata.google.internal`, `metadata.goog`, `metadata`, `instance-data`, `instance-data.ec2.internal`), and blocked non-public IP literals (RFC1918, link-local / IMDS `169.254.0.0/16`, CGNAT `100.64.0.0/10`, IPv6 ULA `fc00::/7` including `fd00:ec2::254`, IPv4-mapped/NAT64/6to4 equivalents, and non-loopback host interface IPs) are refused with `params_not_allowed` before Chromium is launched.
- On browser launch, the helper starts an in-process loopback SOCKS5 policy proxy (`127.0.0.1:<ephemeral>`) and passes `--proxy-server=socks5://127.0.0.1:<port>`, `--proxy-bypass-list=<-loopback>`, `--force-webrtc-ip-handling-policy=disable_non_proxied_udp`, and `--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1` to Chromium.
- The egress proxy resolves DNS once per target host, rejects the entire answer if any resolved IP is blocked or if a non-loopback hostname resolves to loopback (preventing direct, redirect, subrequest, and DNS-rebinding access to metadata/private networks), and dials only the checked IP addresses. Context-level subrequest interception also prevents public or `data:` pages from probing loopback endpoints.

### Capture-Time Screenshot Redaction (`redaction_refused`)

- Before `screenshot` pixels leave Chromium, the helper runs isolated-world capture-time DOM redaction across the main frame, same-process child frames, out-of-process iframes (via dedicated CDP sessions), and open/closed shadow roots.
- Sensitive inputs (password, OTP, payment, credential, and CSS-masked fields) and secret text tokens (combining `@goat2/secret-redaction` and helper observation rules, with a `256 KiB` per-frame text budget that masks all text on overflow) are masked before capture and verified post-capture before restoring the DOM.
- Redaction **fails closed**: if masking cannot be installed or post-capture verification detects a mismatch, the screenshot is discarded and the op returns `{ kind: "refused", reason: "redaction_refused" }`.

### Chromium Sandbox Policy & Explicit Opt-Out

- Chromium's renderer sandbox is enabled by default (`chromiumSandbox: true`) on all platforms, including Linux; `--no-sandbox` is never injected into launch arguments by default.
- Environments that cannot run the Chromium sandbox (for example, unprivileged containers lacking user namespaces) must explicitly opt out by setting `GOAT2_BROWSER_HELPER_SANDBOX=0` (or legacy `GOAT_SERVER_BROWSER_SANDBOX=0`), which passes `chromiumSandbox: false` when launching Chromium.
