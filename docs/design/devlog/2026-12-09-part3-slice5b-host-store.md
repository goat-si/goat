# 2026-12-09 Part 3 slice 5B: host store and thread derivation in @goat2/client

Base: `origin/goat2` @ `a19890a0fb`. Branch `goat2_part3_slice5b_store_derive_thread_client`.

## What moved

- `apps/web/src/host/store.ts` -> `packages/goat2-client/src/hostStore.ts` (HostState, ThreadView, `apply` and its helpers).
- `apps/web/src/host/deriveThread.ts` -> `packages/goat2-client/src/deriveThread.ts` (transcript projection, fenced threads).
- Three pure helpers the store reads moved with it, since `@goat2/client` may import only `@goat2/contracts-rs` and
  its own files: `liveLineWindow.ts` (`trimLiveLines`), `botNotifyDedup.ts` (`botResultWatermarkSeed` sits on the
  whole watermark machine) and `askAnswer.ts`. Each web path is now a one-line re-export, so no web caller changed.
- `cardSelectors.ts` stays in web (it is only re-exported by `store.ts`, and the web shim still re-exports it).
- The store's mutable `appendStream`, `keepTail` and `ToolOutput` share names with `threadSync`'s readonly ones, so
  the package index exports them as `hostAppendStream`, `hostKeepTail` and `HostToolOutput`; the web shim maps them back.

## Verification

- Failing first: `packages/goat2-client/src/{hostStore,deriveThread}.test.ts` failed to load before the modules existed.
- `pnpm --filter @goat2/client test`: 38 files, 255 tests passed; `pnpm --filter @goat2/client typecheck` exit 0.
- `pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat/client-runtime typecheck` exit 0.
- `vitest run src/host src/v1/seam/goat2/timeline src/bot-home` in apps/web: 1240/1241. The one failure,
  `timelineEmbeds.test.tsx` "renders EnvironmentSubagentAvatar ...", is a 5 s timeout under load that fails the same
  way on the unchanged base and passes alone (3/3) with this change.
- `pnpm check:ratchets` exit 0, `goat2-client-impure-imports 0/0`; `python3 scripts/v1-lift.py --check` 0 problems.
