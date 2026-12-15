# Concurrent worktree base fetches

## Design and scope

At `4f6ac622f7ff`, `crates/goat2-host-worktree/src/worktree/prepare/flow.rs:279-321`
fetches before planning or adding a checkout. The only explicit base fetch is in
`create/branch.rs:292-399`. Restore has no separate fetch. GOAT 2 missed the
reported “incorrect old value provided” race when two fetches read the same ref.
GOAT 1 already recognized that form in `apps/server/src/vcs/gitRemoteParsing.ts:108-117`
at `bd37d35b333b`. No protocol, UI or default changes are needed.

- Reuse `admin.rs` common-directory resolution (relative to the invoking checkout,
  canonicalized through symlinks, case folded on macOS). Keep Windows canonical
  paths internal, use native path equality on Linux and account for case aliases
  on Windows. Fail before fetching if the key cannot be resolved.
- Use a separate per-key Tokio mutex so a slow network does not block worktree
  administration. Under a short synchronous map lock prune idle entries and clone
  the active mutex before waiting. Owners and waiters retain it. Never await with
  the map locked or acquire the admin lock. Hold through ref retries and commit
  lookup. Share the guard with Git's exit gate until child exit. After a stall,
  reacquire before pack cleanup and retry so a dying child cannot overlap.
- Allow two ref retries with 50 and 100 ms backoff across the whole operation.
  Match stale old values, ref lock conflicts and lock-file creation collisions.
  Preserve missing-branch handling, redacted errors and one independent stall
  recovery. Never unlink a lock owned by Git. Exhaustion returns the existing
  retryable Fetch failure before creating a checkout.
- Prove the race with concurrent fetches from a checkout and linked worktrees
  against an advanced local bare origin, controlling contention without timing
  assertions. Check attempt counts for simulated conflicts, failure followed by
  Retry, and that unrelated repositories remain independent. Run the crate suite,
  Clippy, formatting, manifest layers, ratchets, discipline and whitespace checks.

## Evidence

- The design review found no P0 or P1. It identified the existing GOAT 1 matcher,
  the need to wait for a stalled child to exit, and the need for the redaction
  fixture to reach fetch after the new repository lookup. All three are covered
  in the implementation or tests.
- Base `2364be2f63c2` has the same worktree sources as `4f6ac622f7ff`.
  At `5ea54aa9c617`, `cargo test --locked -p goat2-host-worktree worktree::tests::fetch::`
  failed all three new cases. A reference-transaction hook held the first real
  update while three other fetches entered from the main and linked checkouts.
  Git reported an inability to update the local ref. Injecting the newer old-value
  diagnostic failed immediately. A held external lock exhausted only two attempts.
- With the code in `f34ad913c941`, `cargo test --locked -p goat2-host-worktree fetch`
  passed all seven tests. Three additional serial runs of the three real-repository
  tests passed. Four callers resolved the advanced tip. The external lock survived
  all three attempts. After its owner released it, Retry made exactly one unlocked
  checkout at that tip. The mutex test also checked cancellation, idle-key pruning
  and concurrent access to another repository.
- NOT RUN: Windows and Linux runtime checks. The hook and named-pipe integration
  tests run on Unix. The mutex and diagnostic tests compile for all platforms.
