# Desktop updater honors the proxy

## Goal
On a computer that reaches the internet only through a proxy, GOAT finds, downloads and installs its desktop updates.
Every update request (feed, delta manifest, delta patch, full installer, each redirect hop) uses the proxy from the
environment, or else the one the operating system is set to, and honors `NO_PROXY`. When the proxy is the problem, the
person is told so.

## Baseline & Audit Evidence
Baseline `b27963d2f4` (2026-12-24). Class C4 (network security, public release path).

- Observed in code: `ElectronUpdaterAdapter.ts:194` falls back to `globalThis.fetch`, `:288` is the only place a request is
  sent (feed, delta and full download all go through `fetchValidated`), `desktopUpdateBackend.ts:502` passes `fetch` only
  when given, and `mainSubsystemInstall.ts` never gives it. Node's `fetch` ignores OS proxies and proxy variables.
- Observed in code: `DesktopShellEnvironment.ts:29` captures the eight proxy variables from the login shell into
  `hostEnv`, while the updater gets `process.env`, so a proxy exported in `~/.zshrc` would be missed even by a fetch that
  reads the environment.
- Observed on Electron 45.7.0 (Linux, headless) with a local HTTP/CONNECT proxy and names that do not resolve directly:
  - `net.fetch` cannot do `redirect: "manual"` (the request dies with "Redirect was cancelled"). `net.request` can: its
    `redirect` event carries the raw `Location`, `file:` and credentialed URLs included.
  - **`await session.setProxy()` resolves before the network service uses it.** The first request afterwards went direct
    in 2 of 2 runs (1 of 15 sessions each). With `forceReloadProxyConfig()` or a `resolveProxy()` read-back: 0 of 15.
  - A new session fetches a spellcheck dictionary from Google through the proxy unless the spellchecker is off.
  - A refused CONNECT is `net::ERR_TUNNEL_CONNECTION_FAILED`, a dead proxy `net::ERR_PROXY_CONNECTION_FAILED`, a dead PAC
    `net::ERR_MANDATORY_PROXY_CONFIGURATION_FAILED`, a tunnel the proxy drops `net::ERR_EMPTY_RESPONSE`. A 407 without usable
    credentials arrives as a *response* with status 407, even for an https URL.
  - `login` repeats for as long as credentials are answered, so wrong ones must be answered once.

## Decisions
1. **Transport: Electron `net.request`** in `updates/updateFetch.ts`, shaped like the `fetch` the adapter already takes. Chromium
   brings system proxies, PAC, SOCKS and the OS trust store. A Node agent would need all of these rebuilt.
2. **`fetch` becomes required** in the adapter and backend options. No `globalThis.fetch` fallback stays, so the compiler
   refuses an updater without the proxy-aware client.
3. **`fetchValidated` keeps every check unchanged**: HTTPS only, per-hop validation, 3 redirects, timeouts, size caps,
   signatures. The new client sends one hop with `redirect: "manual"` and returns the 3xx with the raw `Location`.
4. **Route per hop** (`updates/updateProxy.ts`, pure): loopback target -> direct; `NO_PROXY` match -> direct; `https_proxy` /
   `http_proxy` by target scheme, then `all_proxy` -> that proxy; otherwise the system's. Names are read lowercase first, then
   uppercase, then any case. A value that names no usable proxy is an error, never a direct request.
5. **Own in-memory sessions, one per route** (cache off, spellchecker off, no cookies): app windows keep their proxy settings,
   and no session changes proxy between requests. An environment proxy is applied, reloaded and read back with
   `resolveProxy()`. If the read-back differs, nothing is sent.
6. **Credentials** leave the proxy URL at parse time and are given only to the `login` event of that same proxy host and port,
   once per request. A server's own 401 gets none. They are in no session name, rule, log line or error.
7. **No direct fallback** when a configured proxy fails. It would hide the failure and break an egress policy.
8. **Error**: `UpdateProxyError` (an `UpdateDiagnostic`, 9 locales, one text for a proxy an environment variable names and one for
   this computer's settings, because only the first needs a GOAT restart after it is corrected) for proxy, tunnel, SOCKS and PAC codes, status 407, and any
   failure or timeout before the response headers when the route is a proxy. The `net::ERR_*` code stays visible, so the
   automatic retry still recognises a transient failure. Failures during the body stay as they are and keep the partial file.
9. **Environment** is the live `hostEnv`. A request waits, bounded, for the first login-shell answer, so an early check does not
   miss a proxy that is never cached on disk.
10. **Tests**: `updateProxy.test.ts` (routes), `updateFetch.test.ts` (client against a fake `net`), and
    `updateProxy.electron.test.ts`, which starts the real Electron with the real updater adapter against a local TLS update
    server that is reachable only through a local HTTP/CONNECT proxy. CI sets `ELECTRON_SKIP_BINARY_DOWNLOAD`, so the last one
    is skipped there with that reason and runs wherever Electron is installed.

Surfaces walked: feed check, menu check, automatic check, delta manifest and patch, legacy delta, full download, resume
(`Range`/`If-Range`), redirect, error text in the dialog and log. The host's own updater (Rust) is a separate client.

### Plan audit (independent, Claude Opus 5.6 high): 0 P0, 0 P1, 4 P2, 5 P3
Taken: the error names the variable (P2-2), a dropped tunnel during a download is retried, the `no-cache` request headers Node
sent stay, a failed session setup is not kept, a test covers the `hostEnv` wiring (P3). The boot chunk stays in its budget
(`bootBundle.test.ts`). Recorded as gaps below: P2-1, P2-3, P2-4.

### Code review of `6dfa5cd92f` (independent, Claude Opus 5.6 high): approved, 0 P0, 0 P1, 1 P2, 4 P3
All five taken before the pull request: the proxy lookup after a timeout is bounded to 1 s (a PAC server that never answers held
it for 30 s), a stray `%` in a password, response headers beyond Latin-1, TLS failures no longer blamed on the proxy setting,
and a cancel test that has to see the connection close while Electron runs.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/desktop-updater-proxy` | updater proxy lane | the whole fix | see the pull request |

## Verification Proofs
Node 26.12.1, Electron 45.7.0, Linux x64.

- Red first: `updateProxy.electron.test.ts` with the baseline client (`globalThis.fetch`) -> 10 of 11 failed with
  `getaddrinfo ENOTFOUND updates.goat.test`. The other one asserts that nothing leaks, and nothing was sent.
- Green: the same suite with the fix -> 11 of 11: full and delta update through a proxy
  that asks for a sign-in, redirects to a second host, variables in any case, `ALL_PROXY`, `NO_PROXY`, the system's proxy, seven
  ways a proxy fails, redirect rules, cancel, and no credential in any output. A host that Electron can also reach directly
  shows that no request went around its proxy, ten fresh sessions included.
- `pnpm --filter @goat2/desktop test` -> 2459 tests, 2451 passed, 0 failed, 8 skipped (run without the
  `NODE_DISABLE_COMPILE_CACHE` this session inherited, which breaks three `compileCache.test.ts` tests on the baseline too).
- `pnpm typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:i18n` (9 languages, 0 problems),
  `pnpm check:regex-linear` -> exit 0.
- After `Repo Hygiene` failed on the pull request: the two timers it named are gone from the tests (mocked timers prove the 1 s
  bound exactly, `spawn`'s own `timeout` guards the Electron child). `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0.
  `updateProxy.electron.test.ts` and `updateFetch.test.ts` -> 50 of 50 runs with a busy loop on each of 4 cores.
- NOT RUN: macOS and Windows, a real corporate proxy, PAC files, NTLM/Negotiate.

## Open Gaps
- Chromium cannot sign in to a SOCKS proxy with a user and password. Such a proxy gives the proxy error.
- A proxy from the OS settings that needs a user name and password gives the proxy error: GOAT has no prompt for them. The same
  proxy in `HTTPS_PROXY` with its credentials works. NTLM/Negotiate with the OS account is Chromium's own and is untested here.
- When the login shell does not answer within its deadline, a check uses the system's settings, as if the shell exported no
  proxy. The next check reads what a later answer brought.
- CI has no Electron binary, so the real-proxy test is skipped there. Running it needs one CI job that installs Electron.
- A proxy variable that names a proxy that is gone now stops updates, where they used to go around it. The error names it.
