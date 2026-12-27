# Web v1 debt: give the web-only shared modules an owner and delete the dead ones

## Goal

Lower three ceilings in `scripts/ratchets.json` by removing the debt they count: `v1-seam-pkg-v1-imports` (31),
`unwired-stub-placeholders` (11) and `host-client-lines` (91). No ceiling goes up and nothing a person sees changes.

Out of scope: Rust, native apps, new npm packages, and anything beyond import lines in `apps/web/src/browser/`,
`apps/web/src/artifacts/` and `apps/web/src/rightPanel/`, where other lanes work.

## Baseline & Audit Evidence

- Base `origin/goat2` `0715624813` (2026-12-27). Work class C3: package boundaries.
- Measured at `7444d9056c`: 31, 1 and 90. `host-core-src-lines` fails on the base (88062 / 88000). It counts Rust, and
  this change does not touch it.
- An import graph over every tracked JS and TS file shows `apps/web` as the only production consumer of the 23
  `@goat2/shared` modules the 31 seam files import. With what they import in turn, that is 62 files.
- 45 production files of `packages/shared` (3296 lines) have no consumer outside their own tests.
- The last placeholder is `crates/goat2-host-ws/src/ws/remote_panel/stream/unary.rs:98`. It matches the message an older
  remote host sends, so that the person is told to update that host. It stays
  ([2026-12-09 audit](./2026-12-09-unwired-stub-placeholders.md)).

## Decisions

### Homes

| Kind of module | New home |
|---|---|
| A one-line forwarder to `@goat2/client` | none: callers name the `@goat2/client` path |
| Logic that imports only `effect`, the contracts and `@goat2/client` | `packages/goat2-client/runtime/shared/` |
| Markdown, composer context and terminal output code that needs remark, rehype or `get-east-asian-width` | `apps/web/src/lib/` |
| A helper with one caller | next to that caller |
| No consumer | deleted with its tests |

### Rules

- Callers name the new path. No forwarder stays at the old one.
- Tests move with the code they cover. A test that covers only deleted code goes with it.
- A file over 1000 lines is split along the concerns it already has, because the lifted-file exemption does not follow it.
- An export only tests call, or that no caller has, is removed or made private.
- A seam entry leaves `apps/web/v1-lift-manifest.json` only when its file is gone. No file changes from seam to lifted.
- `packages/shared/src/artifactLinks.vectors.json` stays in place: Rust, Swift and Kotlin tests read it by path.
- `apps/web/src/host/client.ts` holds the `HostClient` class itself. Types and `newId` come from `@goat2/client`.
