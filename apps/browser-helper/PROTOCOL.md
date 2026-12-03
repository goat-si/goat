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
  "method": "initialize" | "probe" | "tab_request" | "shutdown",
  "params": { ... }
}
```

- `id`: Safe non-negative integer (`0 <= id <= Number.MAX_SAFE_INTEGER`).
- `method`: One of the four protocol methods below.
- `params`: Optional JSON object.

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
  - `refused`: `reason`, `receipt?`
  - `unknown`: `reason` (`lost_channel` | `not_in_ledger` | `epoch_changed`)
- When `outcome` is `{ kind: "refused", reason: "browser_not_installed" }`, `result.detail` may carry `{ message, installHint }`.

### `shutdown`

Gracefully stops accepting new requests, closes all tabs and the headless Chromium browser, and replies `{ "ok": true }`. `stdin` EOF triggers the same cleanup after draining in-flight requests.
