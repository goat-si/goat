# Direct browser backend: redaction, outcome contract and egress hardening (PR-BU-4)

## Goal

Agents using the headless and Chrome-backed browser read pages without everyday cookie values turning
into `[REDACTED]`, get the reason a call failed instead of "unknown outcome", and cannot use a loopback
grant, a blocked host or evaluate to reach what the policy keeps from them.

## Baseline & Audit Evidence

Baseline `041eafec55` (`goat2`, contains #7050 `78084f57a0`), 2026-12-23. Paths are under
`crates/goat2-host-screen/src/`. Observed by running the new tests against the baseline production code:

- `direct_cdp/ops.rs` `cookie_values` dropped cookie names, so every caller passed cookie values as field
  values and the name rules of `DynamicSecretRedactor` never ran. `theme=dark`, `lang=english`, `seen=yes`
  and `beta=1` turned a page into `[REDACTED], [REDACTED] [REDACTED] [REDACTED] page`.
- An expression that threw came back as `unknown lost_channel` and latched the tab.
- A screenshot pixel without a current screenshot was clicked at scale 1.
- `tab.fetch` asked the page to fetch a blocked host before the request guard refused it.
- The context proxy let every loopback port through once any loopback page was open (read in
  `direct_cdp/browser.rs`).

## Decisions

- Cookies travel as (name, value) pairs. A preference cookie is spared only when its value is not opaque:
  a run of 12 token characters with letters and digits stays masked whatever the cookie is called.
- Field values keep every check they had in observations, screenshots, PDFs and waits; the redactor adds
  encoded, escaped and `name=value` forms. Observations, screenshots and PDFs match values of four or more
  bytes anywhere; the other operations match 3 to 6 digit values as whole words, and a Korean, Japanese or
  Chinese letter ends such a word.
- Redaction runs in a fixed order: known values that hold 13 or more digits, the static rules, the other known
  values, then card numbers. The static rules read parameter names and token prefixes, so a short known value
  must not mask those first. A token the static rules cut card digits from is masked whole.
- URL parameters are judged by their original names, then known values are matched in the remaining query
  values as written. Known values are normalized once per redactor, so the cost does not grow with the URLs.
- `evaluation_failed` follows the desktop. A parse error ran nothing and is `refused`. A throw is `unknown`
  with the same reason, because earlier statements may have acted; it does not latch the tab. A rejected
  promise counts as a throw even when Chromium reports no stack, and so does every failure on an extension
  tab, where Chromium never reports one.
- A loopback grant is held while the navigation runs and kept only when it lands. Two navigations to one
  origin hold it independently. The proxy checks the exact host and port. A request the Fetch guard lets a
  loopback page make opens that endpoint, so a local app still reaches its API on another port. The Fetch
  domain never pauses a WebSocket, so `Network.webSocketCreated` opens its endpoint by the same rule. The event
  and the connection travel on different channels, so the proxy asks again for up to one second. A socket whose
  script has no source name stays refused: that is how Chromium reports a `data:` frame in the page's process.
- The merge with #7073 (`705ace7875`) gives its network, download and `wait_for_function` replies cookies as
  pairs too, past cookies included. Its route test lets the page call `fetch`, which evaluate now refuses.
- `file_access_not_enabled` after a file chooser opened is a refusal, as for a plain file input: no file was
  attached, although the trigger was clicked.
- The evaluate guard judges the new rules in code only. Enumeration is refused when the argument is itself
  a window, document, navigator or performance object, so `Object.entries(window.__STATE__)` still works.
  The argument may hold the object as one operand (`window ?? {}`), through a name or a computed method.
  `Object.create(null)` stays allowed. String escapes are decoded as V8 decodes them. The refusal names `tab.fetch(url)`.
- `type_text` and `set_value` mark the tab URL stale, which costs one status request before the next call
  that acts.

## Active Branches/SHAs

| Branch | Scope | Tip (date) |
|---|---|---|
| `goat2_bu4_rust_cdp_redaction_security` | this entry | implementation `05b0d556df`, merge with `goat2` `e8e21753a6`, fix `5d5b851a3d` (2026-12-23) |

## Verification Proofs

- `scripts/disk-preflight.sh` -> ok.
- `GOAT2_BROWSER_HELPER_SANDBOX=0 cargo test -p goat2-host-screen` -> 950 passed, 0 failed, 1 ignored,
  three runs in a row at `5d5b851a3d`. The variable is the documented opt-out for Linux hosts that restrict user
  namespaces; without it Chromium does not start there.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings` -> clean.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- New tests against the baseline production code -> 12 fail, each on the behavior above.
- `cargo fmt -p goat2-host-screen -- --check` and `python3 scripts/check-layers.py --manifests` -> clean.
- Independent review of the whole branch, seven rounds on one reviewer. P0/P1 counts by head: `b4c866294e` 0/6,
  `45efed3573` 0/2, `b056cca6a9` 0/0, `77294a61ee` 0/2, `05b0d556df` 0/0, `e8e21753a6` 0/1, `5d5b851a3d` 0/0.
  Every P1 was fixed.

NOT RUN: `scripts/check-ratchets.ts` (the checkout has no `typescript` package), macOS and Windows runs, and a
Chrome extension session with file access turned off (covered by a scripted browser only).

## Open Gaps

- `packages/secret-redaction/src/evaluateGuard.ts` mirrors the Rust guard and does not have the new rules yet.
  The host checks every agent expression with the Rust guard before it reaches the desktop. Next step: port
  `cookie_guard/host_access.rs` with its cases.
- A WebSocket from a worker or a frame of another process is not announced, so it reaches only a loopback
  port already granted or used by a request. Inside a `data:` frame, any
  script with a URL (a `blob:` script, one named with `sourceURL`) still counts as the page's. A page that opens
  its socket later from `eval` code without a source name is refused.
- A WebSocket preview passes the static rules when it is recorded, before the known values are asked, so a cookie
  that holds a card-like number can keep its rest there. `goat2` has the same order.
- Cookie flags are not part of the pair: a 3 to 5 character value of an ordinary HttpOnly cookie is spared.
- A known value that contains a separator and is glued to a number passing the card check still shows its last
  part: cookie `5943232907.DDnT1YfMXg7` in `4242424242424242_5943232907.DDnT1YfMXg7`. The baseline masked it.
  Next step: match known values before `absorb_glued` in `direct_cdp/redact.rs` without widening over ordinary
  words such as `report2026final`.
- Known values that a URL rewrite re-encodes can stay readable: beside a static token in one query value, as a
  query item without a name, or with a space or non-ASCII letter in a path or fragment. The last two are also
  in the baseline.
- The evaluate guard is a static check. Indirect ways to enumerate a window remain, such as a window passed
  through a function parameter or destructured into an existing variable. A local named `top` passed to a call
  can still cause a refusal.
