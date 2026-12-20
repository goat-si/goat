# G2 forward port collision

Rust core job 155935736566 in run 50536900965 failed on frozen goat2
66062a6915318309e6e6a36f23c89c8409adf846. The rust-go topology's nodea reported
EADDRINUSE instead of a forwarding line. The goal was to reproduce contention on
that listener and keep the real Go and Rust CLIs, four topologies, transcripts,
echo checks, startup deadlines and teardown unchanged.

## Investigation and fix

In crates/goat2-pen-cli/tests/g2_mesh.rs:171-176 on the base, free_port released
the listener before the registration, pipe and identity checks. The child did not
bind until line 247. A competing bind during setup reproduced the exact failure
at g2_support/programs.rs:422. The CI log does not identify which socket won.

Commit 908cc4b9262926a964bdd33bcbc44d9794aa7d81 keeps the reservation through setup.
Both CLIs require a nonzero local port. G2 serializes port selection against the
handoff through the child's forwarding line, which follows listen. An initial
review found the lock alone would miss other automatic listeners and outbound
connections. The final version excludes the Linux kernel's ephemeral range
during selection. Only initial candidates already in use are skipped. A failed
forward fails the test on the first attempt.

## Evidence

- A temporary competing listener on rust-go nodea captured the original port,
  causing error 98. The fixed reservation refused the same bind. The committed
  competing-bind assertion also failed when applied alone to the base.
- Linux, Go 1.26.0, cargo test --locked -p goat2-pen-cli --test g2_mesh passed
  3/3. The exact services test passed 50/50 sequential runs with four CPU load
  workers and RUST_TEST_THREADS=4. Each run exercised all four topologies.
- Final independent Codex gpt-6.1-terra high default static review found no
  blockers for a single Linux test process with a stable automatic port range.
  The mutex is process-local. Another process explicitly taking the same port
  during handoff can still collide. Other Unix systems assume default port ranges.

NOT RUN: Hosted CI, other platforms, concurrent copies of the test binary, release gates.
