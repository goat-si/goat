# Wave 19: browser egress, cookie, clipboard and evaluate guard P2 hardening

## Goal

Close four P2 follow-ups left by the B4/D2 hotfix (#5249) and the locator-chain fix (#5259), in the
lane's files only: `apps/desktop/src/preview/automation/egressGuard.ts` (with the new
`egressAddress.ts` split out of it), `cookieEligibility.ts`,
`crates/goat2-host-cua/src/cua/desktop/clipboard_owner.rs`, and the evaluate guard
(`crates/goat2-host-screen/src/screen/tabs/cookie_guard/` with its TS mirror
`packages/secret-redaction/src/evaluateGuard*.ts`).

## Decisions

1. **Worker egress for a person's LAN page.** A ServiceWorker/SharedWorker request (no
   `webContentsId`) on a session that had an agent may reach a private address only when no agent
   tab is active, its initiator is the canonical private-network origin of a page the person has
   open (RFC 1918 / ULA literal, or a `*.local`, `*.lan`, `*.home.arpa`, `*.localdomain` or
   single-label host), and the target has that exact origin (scheme, host, port; `ws`/`wss` map to
   `http`/`https`). DNS answers must be public or private LAN; loopback, link-local, CGNAT and IMDS
   (including `fd00:ec2::254`) stay blocked. Redirects count only when the previous hop was already
   that origin. The check repeats after the DNS lookup, so an agent that becomes active meanwhile ends
   the exception before admission. While any agent tab is active, nothing changes.
2. **Opaque hostname labels.** A hostname-shaped cookie value is public metadata only when no label
   left of the TLD (nor the labels joined, against split tokens) reads like a token: 3+ digits mixed
   with letters at >= 3 bits, 16+ chars with a digit at >= 3.5 bits, 16+ chars at >= 3.8 bits, or 12+
   letters with under 20% vowels at >= 3.2 bits. Over-redaction is the safe direction.
3. **macOS clipboard delta 1.** `ClipboardPlatform::max_copy_change_delta`: one macOS copy is one
   `clearContents` plus one write, so `changeCount` moves exactly once; Windows and Linux keep 4 for
   multi-format writes. `finish_copy_within` / `settle_copy_within` take the bound so every
   platform's rule is tested on any host.
4. **Evaluate guard container flow, linear time.** Rust and TS stay rule-for-rule identical:
   - one stack pass matches every delimiter; scans jump nested groups; exactly-wrapping parens unwrap
     in one step; classification is memoized per alias version; range checks use prefix counts;
     function-body return lookup is cached per alias version with compressed skips;
   - a chain walker follows array literals, spreads, `Array.from/of`, `new Set/Map/WeakRef`, groups,
     container methods (`at`, `pop`, `slice`, `find`, `filter`, `map`, `reduce`, `values().next().value`,
     ...) and index steps, checking every step; iteration callbacks, `for...of` bindings, numeric-key
     and array destructuring from any container take the container's host kind;
   - classification nested deeper than `MAX_HOST_NESTING` (64) is refused instead of recursing, so
     no input near the 64k-unit cap can overflow the stack.
   The `prelude.js` locator script is unchanged and still passes (`leapfrog_tests`; all 24 step-kind
   and mode combinations pass the TS guard).

## Branch / SHAs

| Branch | Scope | Commit |
|---|---|---|
| `goat2_fix-wave19-security-clipboard-p2` | base `origin/goat2` | `51e344a81a` |
| same | four items | `de8e9a95a9` |
| same | Terra round 1 fixes (map/reduce keep, DNS-race recheck, long-label entropy, ratchet split) | `aa9bd4ad8f` |

## Proof

RED observed before each fix: egress LAN worker test cancelled the person's same-origin request;
33 container-flow cases unblocked in both guards; TS guard took 178 s for 8000 nested parentheses (Rust
still running after 60 s against a 3 s bound); every opaque hostname value counted as public; round-1
repros (`[document].map(x=>x)[0].cookie` and five more, DNS race, `qwertyuiopasdfgh.com`) failed on
`de8e9a95a9`. Nested parentheses 4000 deep: 22 s before, 9 ms after (32000 deep: 16 ms).

GREEN on `aa9bd4ad8f` (lidge, Linux):
- `cargo test --locked -p goat2-host-screen --lib`: 533 passed, 45 failed, all 45 `direct_cdp`
  real-browser tests refused `unavailable` (no Chromium on this machine); `leapfrog` 9/9 and
  `cookie_guard::tests` 3/3 pass.
- `cargo test --locked -p goat2-host-cua --lib clipboard_owner`: 17 passed.
- `cargo clippy --locked -p goat2-host-screen -p goat2-host-cua --all-targets -- -D warnings`, `cargo fmt --check`: clean.
- `node --test` egressGuard, cookieEligibility, DeliverySession, browserPolicy: 42 passed.
- `pnpm --filter @goat2/secret-redaction test`: 520 passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): pass.

NOT RUN: the 45 `goat2-host-screen` `direct_cdp` tests that launch a real Chromium (none on lidge);
native macOS/Windows clipboard counters (the platform bound is tested on any host through
`ClipboardPlatform`); a live Electron ServiceWorker on a LAN origin; `cargo test --workspace`.

## Review

Codex `gpt-6.1-terra` (high), read-only: round 1 on `de8e9a95a9` REQUEST_CHANGES (1 P1: callback
methods dropped the host kind, pre-existing on base; 2 P2: DNS-time agent activation, all-letter
opaque labels), all fixed with RED-first tests in `aa9bd4ad8f`; round 2 on `aa9bd4ad8f` APPROVE, P0=0, P1=0.
