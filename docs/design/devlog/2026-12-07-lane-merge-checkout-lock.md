# 2026-12-07: lane-merge.sh owns its checkout for the whole run

Problem (mac-studio, 2026-12-07): two landings ran in `~/Developer/goat2` at once. `scripts/lane-merge.sh` took its
machine lock (`/tmp/goat2-merge.lock`) and the ref lock only around the push (`lock` after `gates`), so while one
landing gated, a second saw the lock free and squashed, gated or rebased in the same checkout: HEAD moved, unresolved
paths appeared, and a third agent's manual rebase moved HEAD under a running gate.

Fix:
- Checkout lock: `<git dir of the checkout>/goat2-lane-merge.lock` (mkdir + owner file with pid, host, pid start time,
  what it lands), taken before the clean check and released last in the EXIT trap, after the checkout is put back.
  A second run waits with a message, or exits 7 with `--no-wait` / `GOAT2_MERGE_NO_WAIT=1`. A holder whose pid is
  gone or reused is taken over (rename, then verify). INT/TERM/HUP exit through the EXIT trap.
- HEAD guard: when HEAD is not the gated candidate after the gate, the run stops (`CHECKOUT CHANGED UNDER THE GATE`,
  exit 1), pushes nothing and leaves the checkout as found.
- "shard_pid: unbound variable": `shard_pid` was a `local` of the gate subshell read by its EXIT trap. SIGINT during
  the `wait` builtin unwinds the function frames first (bash 3.2 and 5; reproduced), so the trap failed, the shard
  run (async jobs ignore SIGINT) was not reaped, and the subshell returned 129, which the main script treated as a
  red gate. The child now lives in a plain `GATE_CHILD` with INT/TERM traps that reap it and exit 130/143.

Tests: `scripts/test-lane-merge.sh` gained a checkout-lock section (fake gate child via
`GOAT2_MERGE_TEST_GATE_HOOK`): a second run in the same checkout leaves HEAD, reflog and files untouched while the first
gates and lands after it; `--no-wait` exits 7; the lock is released after success, a red gate, SIGINT (exit 130, child
reaped, no unbound variable, nothing pushed) and a foreign HEAD move; a dead holder's lock is taken over. 158/158 ok.
