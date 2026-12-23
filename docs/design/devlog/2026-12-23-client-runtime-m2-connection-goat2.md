# client-runtime M2: connection, relay, rpc, platform, authorization and goat2 into @goat2/client

## Goal

Move the production files of `packages/client-runtime/src/{goat2,connection,relay,rpc,platform,authorization}` that web,
desktop or another package reaches into `@goat2/client`, point those importers at `@goat2/client/...`, and lower
`client-runtime-nonshim-prod-files`. Files only the React Native app reaches stay untouched until that app is removed.
Nothing under `apps/mobile` changes.

## Baseline & Audit Evidence

- Base `aac231cf0d` (2026-12-23). Class C3: package boundaries and exports, no wire contract or behavior change.
- Observed (`scripts/lib/ratchet-lattice.ts`): 353 files counted, 116 of them in the six directories.
- Observed (import graph over `apps`, `packages` and `scripts`: relative paths, package subpaths, `import()` and
  `vi.mock` followed transitively; the `apps/web` TypeScript program lists the same files):

  | Reached by | Files | Action |
  |---|---|---|
  | web and the React Native app | 3 (`connection/environmentLoopbackUrl`, `connection/desktopLocal`, `goat2/shellLive`) | move, leave a forwarder |
  | web or packages only | 0 | |
  | the React Native app only | 104 | leave |
  | React Native tests only | 1 (`connection/supervisorTestSupport`) | leave |
  | only files and tests inside client-runtime | 8 (`connection/layer` and 7 test helpers) | leave |

  `apps/desktop` resolves no client-runtime file.
- Open pull requests 7075, 7082 and 7067 touch none of the files this slice changes in `apps/web`.

## Decisions

- `connection/desktopLocal` and `connection/environmentLoopbackUrl` go to Zone B (`runtime/connection/`). The
  `@goat2/shared/hostClassification` import becomes `@goat2/client/host-classification`, which it already forwards to.
  No `@goat2/shared` module moves here (the sibling lanes own those).
- `goat2/shellLive` mixes three things, and Zone B allows neither timers nor the bare `@goat2/client` barrel, so it
  splits by what each part needs. The zone allowlists do not change.
  - `SessionHostClient` (the only part web uses) goes to Zone A, `src/hostClient/session.ts`,
    `@goat2/client/session-host-client`.
  - The persist throttle goes to Zone A, `src/shellPersistThrottle.ts`, `@goat2/client/shell-persist-throttle`. It
    declares the two timers it calls, as `src/shared/clock.ts` does.
  - The project equality and remote machine helpers go to Zone B, `runtime/goat2/shellLive.ts`, which re-exports the
    throttle by name so the old path keeps every name its callers import.
- The `@goat2/client-runtime/goat2/shell-live` package export goes: web was its only importer.

## Open Gaps

- 113 counted files stay in the six directories. They leave with the React Native app.
