# Account recovery on a new computer: Pen and host API (issue #7089, PR A)

## Goal

A person who moves to a new computer gets back into their account without help. A denied or slow join explains itself and
goes on when it can. When every old machine is gone, the new one can become the account's fleet, and an old machine that is
still around says who displaced it.

Work class C4 (account admission, sign-in, signed proofs, persisted state). Branch `feat/7089-a-pen-host-account-recovery`
into `goat2`. The screens and the login service's side are separate changes.

## Baseline & Audit Evidence

Baseline `3c7479401e` (2026-12-24). Read in the code at that commit.

- `pen/internal/daemon/pending.go`: every denial lasted 24 hours, could not be listed or ended, and kept no name.
- `pen/internal/daemon/account.go`: a dial error lost its close code on the way up, so a member that went away read as a
  refusal and ended the join. `account_join.go` did the same with every error it did not know.
- `pen/internal/daemon/ops.go`: joining by invite left the account join running, which then reported a conflict.
- The login service kept an account's first mesh for good. Only support could change it.
- The Rust Pen mirrored each of these.

## Decisions

1. **Denials** last 15 minutes, then 2 hours, then 24 hours within a rolling day. `pending.json` keeps the old `denied` map as
   the only thing that refuses a key, so an older Pen reads the file unchanged. `denyMeta` holds the details. Listing and
   clearing them is local only and shows no key.
2. **What ends a join** is a refusal with a reason, a mismatch, or records that do not verify. Anything else keeps waiting
   until the sign-in expires. A member that refused is remembered, so it cannot be bypassed by going offline.
3. **A waiting machine asks** the member that queued it what became of its request (`check-pending`, every 10 s). The answer
   depends only on the session's own key. An older member refuses the question and the join goes on as before.
4. **An invite join** ends the account join in the step that publishes the new mesh, and finishes the waiting sign-in when
   it is for that mesh. Otherwise the answer asks for a sign-in.
5. **A fleet reset** has its own sign-in, which can do nothing else. The machine syncs and checks itself before it asks the
   service, because the service then takes the account from the old machines. A sign-out, a deletion or a newer sign-in ends
   it at any point. After a lost answer, a new reset sign-in binds without displacing anyone again.
6. **One reset request waits 100 s** for the person's confirmation, then answers `fleet_reset_waiting` (host status 428). The
   caller repeats the same request. The host's own limit is 180 s, which leaves time for the reset itself.
7. **Host routes** for denials and the reset are on the local router only, behind the remote lockout guard. A reset sign-in
   gets no direct provider URL and leaves no browser handoff.
8. The Go token string from the HTTP decoder cannot be wiped from memory. The copies Pen keeps can be, and are.

## Active Branches/SHAs

| Commit | Scope |
|---|---|
| `a146ead89d`, `0ddf4d7f20` | Go Pen: denials, joins, invites, fleet reset |
| `731bf6182c` | Rust Pen, and the scenarios that compare both programs |
| `d697371dbf` | Contracts and host routes |
| `9d37b3fa34`, `a330975af3`, `59489e5387` | Fixes from the review and from Clippy |

## Verification Proofs

On `59489e5387` unless noted. Only this entry was added after it.

- `go test -race -count=1 ./internal/daemon/... ./internal/mesh/... ./internal/login/...`: ok. Run on `a330975af3`, whose Go
  code is the same.
- `cargo test -p goat2-pen-proto -p goat2-pen-store -p goat2-pen-node -p goat2-pen-cli`: 828 passed, 0 failed. It includes
  the tests against Go's recorded answers and the scenarios that run daemons of both programs side by side.
- `cargo test -p goat2-contracts -p goat2-host-ws`: 1705 passed, 0 failed, 1 ignored.
- The five changed crates in one command: 2363 passed, 1 failed, 1 ignored. `owner_name_and_invite_answers` compares the order
  of JSON members, which changes when `goat2-pen-node` is built together with the host crates. It fails the same way on the
  baseline and passes in the Pen command above.
- `the_dashboard_answers_as_go_does` needs Go 1.26, the version in `pen/go.mod`. Go 1.27 words one JSON error differently. The
  Rust runs above used Go 1.26.
- `cargo clippy --all-targets -- -D warnings` on the five crates and `goat2-pen-cli`, `cargo fmt --check` and
  `node scripts/check-discipline.ts`: clean. `cargo check --workspace --all-targets --locked` passes.
- Independent security review, two rounds. The first, on `d697371dbf`, found one blocker: a reset nobody confirmed held up the
  next one for ten minutes. The second, on `9d37b3fa34`, passed with no blocker. The one P2 it added is fixed in `a330975af3`,
  which came after the review.

NOT RUN: a reset against the deployed login service, the full workspace tests, web and mobile tests, macOS and Windows.

## Open Gaps

- The screens for denials, the reset and the displaced notice.
- No test cancels the Rust sync that runs before a reset's checks, and none has a member hang while the Go watcher refreshes
  a QR code.
