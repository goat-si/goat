# OpenCode 2 I/O slice (runtime, probe, text generation, usage limits)

Branch `goat2_opencode_native_v2io`. Ports `apps/engine-helper/src/engines/opencode2/`
`runtime.ts`, `probe.ts`, `textGeneration.ts` and `usageLimits.ts` to
`crates/goat2-engine-opencode/src/v2/{runtime,probe,text_generation,usage_limits}.rs` (with
`sdk_call.rs` for the SDK's error shapes and `collate.rs` for `localeCompare`), reached from
`crate::v2::probe` and `crate::v2::generate_text`.

Decisions:

- The 2.x probe takes the dispatch's selection and start time (`crate::v2::probe(params, selected,
  started)`), as index.ts:191-198 passed `select` and `startedAt` to `probeOpenCode2`: no
  second `--version` run, and selection counts against the 25 s budget. `src/seam.rs` notes this
  in its entry point list; `src/factory.rs` `probe_report` calls it.
- Text generation cleans up when the host drops it (the factory's `tokio::time::timeout`, a cancel):
  a `Cleanup` guard spawns interrupt, session delete, runtime close and then scratch removal, as
  the TS `finally` did on abort and as the v1 port's `Cleanup` does.
- The strict (2.x) announcement accepts `server listening on <url>`, what a real OpenCode 2.0.28
  prints, besides the `opencode `-prefixed form. The helper's opencode2/runtime.ts:135 required
  the prefix and could not have started a real 2.x; GOAT v1 matched the unprefixed text
  (provider-opencode openCodeServerUrl.ts:3). Exact loopback host and port are still required.

Verification at 55aad93a8d: `cargo test -p goat2-engine-opencode` 308 passed, 0 failed;
`cargo fmt -p goat2-engine-opencode -- --check` clean; `python3 scripts/check-layers.py
--manifests` 0 violations. `cargo clippy -p goat2-engine-opencode --all-targets -- -D warnings`
fails on `dead_code` only (unwired session-slice modules, seam fields, and the runtime stream API
the session will call). Live: `tests/live_opencode2_io.rs` (ignored) against a real OpenCode
2.0.28 in scratch XDG folders: probe Ready with 12 models, usage cleared (limits route 404, no
legacy credentials), `generate_text` with `opencode/big-pickle` answered `{"word":"pong"}`
and left no scratch folder.

NOT RUN: an external-server live check; Windows (the owned-process tests are Unix-only).

