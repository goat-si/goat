# Frozen text from the retired React Native app

The parity tests read these files. They come from tag `archive-rn-mobile-legacy-20261223` (branch `archive/rn-mobile-legacy`)
and never change. The `.txt` ending keeps TypeScript tools away from them.

| File | Source under `apps/mobile/src/` | Contents |
|---|---|---|
| `root-stack-routes.txt` | `Stack.tsx`, `features/settings/goat-settings-screens.ts` | only the lines that declare a route |
| `thread-feed-placeholder.txt` | `features/threads/ThreadFeed.tsx` | only the empty thread's placeholder |
| `MobileBotSvgChips.txt` | `features/goat-bot/MobileBotSvgChips.tsx` | whole file |
| `SurfaceUseIcons.txt` | `components/ui/SurfaceUseIcons.tsx` | whole file |
| `markdownFileIcons.txt` | `lib/markdownFileIcons.generated.ts` | whole file |
| `contextChipIcons.txt` | `lib/contextChipIcons.generated.ts` | whole file |
