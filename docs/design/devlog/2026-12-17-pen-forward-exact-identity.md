# goat2-pen forward: exact identity binding (--node / --noise)

## Goal

`goat2-pen forward` can bind its local port to exactly one Pen member by identity,
`goat2-pen forward --node <nodeId> --noise <noisePub> <localPort> <port>`, the way the exact form of
`goat2-pen pipe` does, so a caller that knows a member's identity never reaches another machine through a
name, prefix or ssh-alias collision. The name form `goat2-pen forward <localPort> <node>:<port>` stays as it was.
No wire change.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `ef62e52a1f` (2026-12-17).
- Inferred from code at that commit: `pen/internal/cli/forward.go:55` resolved its member only through
  `Resolve` (name, nodeId, a 4+ character nodeId prefix, the `goat2-pen-` ssh alias prefix), so forward had no
  way to pin a member's Noise key. `pen/internal/cli/pipe.go:108-121,149-153` already has the exact form, with
  `ResolveExact` (`pen/internal/cli/resolve.go:65-78`): exact nodeId and `noisePub` text, no fallback.
- `daemon.OpenTCPVia` (`pen/internal/daemon/push.go:229-235`) dials with `m.NoisePub` as the responder's static
  key, so a member resolved exactly also makes every session's handshake prove that key.

## Decisions

- Lead (this lane): the exact form reuses `ResolveExact` unchanged; forward adds no lookup of its own.
- Either flag, even given empty (`flagPassed`), selects the exact form, which then needs both flags. An empty
  `--node` therefore never falls back to the name form (pipe tests only for non-empty values; pipe is unchanged).
- The exact form checks the shape first (nodeId: 26 lowercase base32 characters; key: `ident.DecodeKey`) and
  takes a bare `<port>`; a `<node>:<port>` target next to `--node` is refused. Each refusal happens before the
  command listens or dials: exit 2 for usage, 1 for the rest, as the name form's codes are.
- `RunForward` became a thin wrapper over `forwardCmd(ctx, args, stdout, stderr, listen)` so tests supply
  the listener; the stop signals are still registered only after the command listens, as before.
- `--node` and `--noise` may each be given once (a second one, before or after `--`, is a usage error), so a
  later flag can never replace the identity an earlier one named.
- Docs: help line in `pen/main.go`; a paragraph in `pen/protocol/CONTRACT.md` section "Exact dial and the ready
  line". The Versions table is for wire changes and is not touched.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/29b25a3e` | PR-A lead | forward exact form, tests, docs | `cc7432b5fc`, review fixes on top (2026-12-17) |

## Verification Proofs

- Failure first, on `ef62e52a1f` plus the test file and the `forwardCmd` split only:
  `go test ./internal/cli -run 'TestForward(NodeAndNoise|NodeRefuses|ByName)' -count=1` -> FAIL; every exact-form
  case printed `flag provided but not defined: -node`; `TestForwardByNameStillForwardsAndKeepsItsUsage` passed
  (the name form before the change).
- After the change, on `cc7432b5fc` (observed):
  - `cd pen && go vet ./... && go test ./... -count=1` -> exit 0, every package `ok`.
  - `go test ./internal/cli -race -run TestForward -count=3` -> ok.
  - `node scripts/check-ratchets.ts` -> exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0
    findings; `git diff --check origin/goat2 HEAD` -> clean.
- Tests (`pen/internal/cli/forward_exact_test.go`): exact binding forwards end to end (flags before, after and
  with `=`); 15 refusal cases (a member's name used as `--node`, another key, uppercase, prefix, ssh alias,
  malformed keys, `<node>:<port>` target, port 0, either flag alone, empty values, wrong arity) each refuse with
  the expected exit code and message, never call the listener and never dial (counting relay at 0); the name form
  still forwards by name, ssh alias, nodeId and prefix and keeps its usage line.
- Independent review (Codex `gpt-6.3-astra`, high) of `cc7432b5fc`: APPROVE, 0 P0 / 0 P1. Fixed before the
  push: repeated identity flags refused (P2), stop signals registered after listening again (P2), the contract's
  revocation sentence limited to what the daemon's watch sees (P2), `ident.ValidNodeID` reused and the test
  helper's early-exit path made race free (P3). Kept: a flag error now prints the two new flags' defaults (P3).
  After the fixes: `go vet ./...`, `go test ./internal/cli -count=1` and `-race -run TestForward -count=3` ok.
- NOT RUN: Windows and macOS runs of the new tests (CI `Pen (Go)` covers them when opted in).

## Open Gaps

- `parse` (`pen/internal/cli/common.go`) reads flags again after `--` once a positional follows it, for every
  command that uses it; forward's identity flags are protected by the once rule, other commands are unchanged.
