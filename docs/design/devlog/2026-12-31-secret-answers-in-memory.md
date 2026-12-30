# Answers to secret requests stay in memory

2026-12-31, `crates/goat2-host-secrets`.

**Before.** What a person typed into a secret request was a plaintext file, `secrets/secret-request-<id>.bin`, for up to 24 hours.

**Now.** `HeldStore` keeps answers in the memory of the host.

| Answer | Longest life |
|---|---|
| Login, secret | 15 minutes |
| Value from another machine's Vault | 10 minutes, or the end of the run |
| Card, sign-in code | 5 minutes |
| Security code of a card | 1 minute |

- Nothing done with an answer makes it last longer. The wall clock and a timer both end it.
- A thread has at most four unused answers. A fifth is refused. Its card stays open, except for a sealed answer from a phone, which
  uses its card up.
- A restart of the host ends every answer.
- The host deletes answer files of older versions when it opens the store, and again with every sweep.
- `FileSecretStore` refuses to take an answer, so no caller can bring the files back.

**Unchanged.** A request with `delivery: file` still writes its value to an owner-only file for up to an hour, because the
agent's own shell reads it. The salt that names those files stays on disk.

**Known limits.** A fifth answer shows the general text "Could not store the secret." A schedule whose approval takes longer than 15
minutes needs its webhook secret again. `CardDetails` in `goat2-contracts` does not wipe itself, so a copy of the number can stay in freed
memory. A goal resume that fails after its turn started does not end a value from another machine early
(`goat2-host-core/src/core/actor/started/goal_control.rs`); the value's own limit still ends it.

**Proof.** The suites of `goat2-host-secrets`, `goat2-host-mcp-catalog` and the secret suites of `goat2-host`, `goat2-host-mcp-dispatch` and
`goat2-host-mesh` pass on Linux. Seven deliberate breaks, one for each new rule, each made a test fail: the time limits, both wiping
timers, a security code put back after a fill, the limit for each thread, an answer overtaken by the end of its run, and leftover copies
in the file store.

NOT RUN: tests that need Chrome or the desktop driver in `goat2-host-screen` and `goat2-host-cua`. They fail on the machine used, with and
without this change.
