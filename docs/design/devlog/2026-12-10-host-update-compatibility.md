# Desktop and host compatibility across updates

Base revision `def37a42ed3c1632db5c97104cb2d8b177e4a346`.

[Decision Log]

- Purpose and intent. Let an updated desktop reconnect to an active local session and prevent an older desktop from taking the server backward.
- Existing constraints. The desktop already verifies the bundle and identifies the process from the private host record, live health response, and owner-generation log. The regular “keep running” command makes the host a service. A replacement needs app ownership and a host-side idle decision.
- Alternatives considered. Inferring protocol compatibility from a version difference cannot establish that a breaking wire, store, or helper change is safe. Hashing the full protocol would disallow capability-gated additions that older servers can handle.
- Selected approach. The Rust host and the desktop packager read `crates/goat2-host-kit/src/desktop-host-compatibility.txt`. The running host reports its stamp on `/health`. The target app embeds the stamp and its bundled host release in `app.asar/build-info.json`. The updater checks the verified target's stamp, version and train against the identity-checked running process before offering a live handoff and again before handing off.
- Rationale. The target app determines what the new UI needs. The release tag separately determines which host may safely replace the currently running one. The Linux extracted archive and macOS application directories can expose their verified metadata before install.
- Benefits, tradeoffs and effects. Multiple releases can share an epoch. An unknown stamp or inaccessible target metadata rules out a live handoff. Maintaining the epoch is a release responsibility. Change it when a new UI requires a host feature without capability negotiation, a running host is incompatible with the new storage behavior, or a helper path or ABI used by that running host changes. The stamp does not certify migrations. Keep compatibility fixtures and the historical upgrade tests alongside it.

## Process ownership

An authenticated `POST /lifecycle/release-for-update` carries the instance ID identified during staging. The server keeps its app ownership and rejects the old UI's stdin EOF or owned stop after the handoff. A new desktop can still retire this host after its work finishes. Regular service detach, explicit stop, and normal shutdown retain their original semantics.

A replacement request to `POST /lifecycle/stop-if-idle` carries both the server instance and intended bundle host version. The host checks both before acquiring the existing run-admission fence. Legacy unversioned requests, a stale instance, backward or cross-channel releases, and mismatched unorderable dev builds are refused. A same-version manual restart still works. The desktop checks the version before making a replacement request even to a pre-contract host. Once a desktop observes a newer release it will wait for that host to return if its process temporarily vanishes. These guards cannot change the behavior of already shipped binaries when both processes predate the guard, or when an operator launches such an old host directly on a stopped data directory.

## Checks

- `node --test apps/desktop/src/hostAttach.test.ts apps/desktop/scripts/write-build-info.test.ts scripts/release/package-mac-release.test.ts` passed 80 tests. Scenarios cover a simulated multi-release jump with live work, retaining instance and ownership until idle, target stamp mismatch and absence, returning to an older desktop, and the restart gap after observing a newer host.
- `cargo test -p goat2-host --test lifecycle_routes` passed. A real host confirmed busy-work fencing, failed stale and unversioned requests, update release surviving an owned stop, and ordinary detached-service semantics.
- `cargo test -p goat2-host-service --lib desktop_replacement_accepts` passed the release ordering and unknown-version refusal cases.
- `pnpm --filter @goat2/desktop typecheck` passed the host changes.
- NOT RUN: signed historical installers on macOS, Linux and Windows. Process-fixture tests use separate local host processes and model app.asar with a directory.
