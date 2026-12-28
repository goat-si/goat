# Workspace and egress isolation

Base `a36883c2ef89cdb6815314341f5ddd3b42629fc2`, implementation `f96ff0962d34b9f91419878ed5f24d4c0223d22b`. The lane covers five Rust crates. The host core, engine adapters, contracts and default runtime mode stay unchanged.

## Decisions

- Keep the network client in `crates/goat2-host-kit/src/pinned_fetch.rs`. The existing HTTP dependency moves from development to production there. The sandbox launcher keeps its original dependencies. Fetch consumers in the MCP and connector crates belong to a follow-up.
- The project store reads `workspace-policy.json` beside `projects.json` when opened. The file is an array of objects with an absolute `root` and optional booleans `untrusted_project` and `acknowledge_sensitive_root`. Both default to false. Distrust applies to descendants. An acknowledgement applies only to the exact canonical root and its use emits a warning. Restart the host after changing the file.
- Skill discovery and file reads share the restrictions. The instruction head reader is used by `crates/goat2-host-forge/src/forge/git_actions/text_context.rs:762` at the base. The provider adapters own their own instruction discovery. Provider-native settings, detached child-session propagation and UI controls remain separate work.
- At the base there is no managed Git credential daemon. The revised assignment isolates carry and snapshot commands. Failed creation of a new carry checkout attempts a clean rollback. Ordinary checkout retry semantics stay unchanged.

## Evidence

The initial Linux regression runs failed on authority mismatches, mask aliases, reviewer framing, workspace registration, carry configuration, nested repositories, hook cleanup and concurrent placeholder publication. The first combined run of the five affected packages passed 1,812 top-level tests with 15 ignored. Review of `f96ff0962d` prompted additional tests of TLS framing, launch-end revocation and unavailable policy roots. All ten focused checks passed after the revision. The delivery report records the final commit and gate totals.

NOT RUN: Windows and macOS runtime checks, live Bubblewrap launch and the optional package ratchet suite. This Linux worktree lacks the Windows target, Bubblewrap and installed Node dependencies.

Review of `9cb08bdbb90d764f86ee22a9965f31fdf9c15bff` identified two more lifetime issues. The policy now retains the configured name and the original canonical checkout. A shared guard owns Windows listener threads through launch errors and successful exits. The former Windows-only serving function was removed. The two focused checks passed on Linux. Native Windows launch remains unverified.
