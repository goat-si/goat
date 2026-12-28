# The Codex skill a message names is the one its row shows

## Goal

When Codex and a host folder both have a skill of one name, the provider row shows Codex's copy (#7651). A message
that names it with `$name` has to run that copy too. Based on `6fb06edf28`.

## Baseline & Audit Evidence

- Observed: `goat2-host-core` learns an engine's own skills only from `EngineSession::native_skill_snapshot`
  (`crates/goat2-host-core/src/core/actor/started.rs`). Codex did not answer it, so the host put its own copy into the message.
- Measured with Codex CLI 0.180.0 in a scratch home, with a local model server that kept the requests:
  - Two skills of one name: a plain `$review` runs neither. A `skill` input item with a path runs that one, once.
  - `skills/list` gives a workspace's skills (scope `repo`) also when the project is `trust_level = "untrusted"` or has no
    trust level, and `$name` runs them.
  - After `skills/extraRoots/set` the list holds the host's skills too. A folder of Codex's own that is also an extra root,
    as GOAT sends them, loses the scope `repo` and its place in the order.
  - `skills/changed` came between 0 and 4 seconds after a change, and changes close together were merged into one.
  - A fresh app-server started in about 80 ms and listed the skills in about 10 ms (Linux x64).

## Decisions

- **One list for the row and the session.** The snapshot reads the list the way `probe_workspace` does, from a short-lived
  app-server without extra roots. The session's own app-server cannot tell its skills from the host's, and a list kept from the
  start of the session would go stale.
- **Only when a message names a skill.** The host now asks an engine for its skills only when the text has a `$name`. That
  holds for Claude too, which used the answer only for such names.
- **The copy goes along by path.** `turn/start` and `turn/steer` carry a `skill` item for each of Codex's own skills that the
  author names. Without it Codex would run no copy at all of a shared name.
- **Trust comes from the host**, as for the other engines (`CodexEngineOptions::workspace_trust`). It covers the row and the
  session, follows links, and without a policy no workspace is trusted.
- A bot's skill limits hold for the snapshot. Confined sessions report nothing, as before.

## Verification Proofs

Linux x64.

- Failed before, pass after: the five first tests of `crates/goat2-engine-codex/tests/engine/native_skills.rs` (the shared name on
  start, the first enabled copy, an untrusted workspace, a link into one, the provider row), and
  `a_link_into_the_project_needs_the_hosts_answer` for the review's P1. The other tests were written after the change.
- `cargo test --locked -p goat2-engine-codex`: 748 passed, 0 failed, 10 ignored.
- Real Codex CLI 0.180.0 through the driver, with a scratch home and a local model server
  (`live_codex_runs_its_own_copy_of_a_name_the_host_has_too`, ignored by default): only Codex's own copy reached the model.
- Host, all passed: 31 tests of `goat2-host-engines`, 6 of `goat2-host-core`, 3 of `goat2-host` `core_behaviour` and 7 of
  `goat2-engine-claude` `skill_dispatch`. Clippy with `-D warnings` on the four changed crates, format, layers, ratchets and
  discipline are clean.
- Independent review (`gpt-6.1-terra`, xhigh), one round on `8ed6d85d89`: 0 P0, 1 P1, 1 P2. P1: without a policy a skill that links
  into the project still counted as the person's. P2: preparing the Codex home could block past the host's deadline. It now runs off
  the async worker. The fixes were not reviewed again.
- NOT RUN: macOS, Windows, CI, a session behind a Vault fence, a test for the P2 fix, the full suites of the host crates.

## Open Gaps

- In a workspace the person does not trust, GOAT neither shows nor sends the workspace's skills, but the text still holds
  `$name`. Codex runs its own workspace skill for that when no other skill has the name. It did so before this change.
- With a Vault fence installed, the account's settings are still read on the async worker, as at every start.
- If the list does not arrive within the host's 5 seconds, the host puts its own copy in, as before this change.
