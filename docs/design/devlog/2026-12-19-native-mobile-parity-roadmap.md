# 2026-12-19 RN -> GOAT 2 native mobile parity master roadmap (mirror)

- **Canonical document:** https://goat2.lidgeai.com/prd/native-mobile-parity-roadmap (goat2-design `main` `aec2aee`, Cloudflare Access)
- **Base:** `origin/goat2` `e9ddb6dbec39`; open native/mobile PR heads read on 2026-12-19 (listed in the canonical document, appendix C)
- **Type:** docs only. `$cxc-pabcd` cycle: 8 read-only research slices, independent A-Gate and C-Gate (all `xai/grok-4.7`, high), Opus 5.5 lead.

## Result

- 40/40 RN feature folders accounted for (the brief said 39 but listed 40), plus `components`, 14/14 native modules, `i18n`, and the non-feature trees (`state`, `lib`, `connection`, `persistence`, `native`, `widgets`, `perf`, root files).
- Release reachability (A-Gate): LIVE 36, FLAGGED 2 (`showcase`, `cloud` via `GOAT_CONNECT_ENABLED = false`), DORMANT 2 (`development`, `observability`).
- Disposition of the 40 folders: port 36, post-cutover 1 (`cloud`), RN-only drop 3.
- Measured size: RN `apps/mobile/src` non-test 364,689 lines; iOS 38,226; Android 38,423; `goat2-client-core` + `goat2-client-ffi` 127,299.

## Waves

7/8 land open audit and design PRs (7A/7B first) -> 9F live client binding, RPC contract map, send-first outbox, hot-shell paint -> 10 iOS RN 1:1 clone (10A-10J) -> 11 browser and device preview, voice, find, board, SVG -> 12 bot chat, routines, decisions, notifications and widgets, sharing and QR approval, iPad split and keyboard, composer triggers (12H Android fold groundwork) -> 13 Android mirror per verified iOS lane -> 14 live host E2E and cutover (iOS first, Android after 13). RN stays the production app until the gates pass; native preview builds ship under `si.goat.goat2.native`.

## Top findings

1. Native release builds bind `UnconfiguredGoatCoreClient` / `UnboundGoatCoreClient`: every native screen is fixture data until 9F.
2. #6485 calls host methods that do not exist (`terminal.list`, `files.list`, `diff.snapshot`, `pull_request.list`, `pr.list`); contracts use `terminal.open`, `projects.listEntries`, `review.getDiffPreview`, `pullRequests.list`.
3. Navigation rule broken: native Library hosts settings cards (origin and #6509), and the avatar opens the machine picker. RN: avatar -> `AccountMenuPopover` (Account, Paired hosts, Pull requests, Media Studio, Usage, Settings, Pair a machine); Library is only Files | Memory | Artifacts.
4. Two settings trees in flight (10D #6506 and 10G #6511); 10C edits 7I glyph files; 10E #6512 renders SVG through a WebView while RN renders agent SVG natively.
5. Rust send-first outbox, sealed offline approvals and hot-shell cache exist but native apps do not call them.
6. iPad splits on raw 720pt width instead of the UIKit size class; Android has no split between 600 and 839dp and no fold/hinge/Duo handling.
7. No arbitrary SVG rendering, 56 file icons, 15 context-chip icons, 23 bot stroke icons and 18 connector marks missing; no path drift test.
8. Owner decision recorded: floating chrome uses native iOS 26 Liquid Glass (`glassEffect`, `GlassEffectContainer`) with a frosted fallback; content stays opaque.

NOT RUN: iOS/Android builds, simulators, devices, `mobile-paired-e2e`, `NativeDesignGateTests`. All status calls are from git source reads.

