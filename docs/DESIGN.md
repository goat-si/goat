# GOAT 2 design guidelines

Status: draft 2026-11-28. Read this before drawing a screen or writing a component. Screen SSOT:
Paper [GOAT 봇 워크스페이스 · 봇 홈 — SSOT](https://app.paper.design/file/01M8GDWPDQSBBWW8RMTG12PGCC).
Paper ↔ code rules: [PAPER.md](PAPER.md). Motion: [MOTION.md](MOTION.md) and the live [motion playground](motion/playground.html).

How the references keep their guidelines, and what we take:

| Product | Where the rules live | What we take |
|---|---|---|
| Hermes Agent (`NousResearch/hermes-agent`, MIT) | `apps/desktop/DESIGN.md`, 656 lines: principles, IA, surfaces, tokens, one Button/Badge, states, motion, checklist | The document shape, "tokens not literals", "style lives in the primitive", "intent before automation", the face clock |
| OpenBot (`CopilotKit/OpenBot`, MIT) | `docs/app-guidelines.md` + a token package + tests that fail the build when a screen breaks the look | One color scheme, numbered look rules, a guard test with a shrinking allowlist, `lib/motion.ts` |
| openmuse (`CopilotKit/openmuse`, MIT) | `docs/EXPERIENCE.md`, 26 lines | Short experience rules: composer stays open, avatar tap = activity, structured review screens |
| Meta Muse / Grok Bot | Design blog posts | Avatar carries state; status answers "what is my agent doing right now"; layered disclosure |

## Principles

1. **Bots first, threads one level down.** The roster is home. The chat shows only what the bot
   says and what it needs you to decide: bot messages, your messages, decision cards. Worker
   threads, steps, evidence and sub-runs never appear in the chat. They live in the right panel:
   Overview → Threads lists them, and opening one replaces the Overview with that thread.
2. **Always say what ran.** Every run shows its provider chip. Model next to it where a person
   chooses or reads results. Full runtime only in Overview → Runtime.
3. **Answer "what is it doing" in layers** (Muse): avatar motion → one-line status → chat
   message → thread in the right panel. Each layer is opt-in.
4. **Intent before automation** (Hermes): do not open panes, move focus or navigate because a tool
   produced something.
5. **Tokens, not literals.** No hex, rgb or px in a screen. A new value is a token change.
6. **Style lives in the primitive.** Call sites pick a variant, not override padding or color.
7. **Color means one thing.** Controls stay neutral ink. One blue dot (`needs`, `#0169CC`) for
   needs-you and unread; failed and done are ink text, not hue (decision 2026-11-28, see DECISIONS.md).
   Exception: Needs sign-in / Needs repair dots are red `#D83A3A` (decision 2026-11-29), not the
   needs-you blue. Provider marks keep their own brand colors and appear only inside the chip.

## Foundations

| Token | Value | Use |
|---|---|---|
| `--color-background` | `#FFFFFF` | Chat, overview |
| `--color-panel` | `#F7F7F8` | Roster frame |
| `--color-foreground` | `#111113` | Text, primary buttons, working ring |
| `--color-muted-foreground` | `#5E5E64` | Secondary text |
| `--color-faint` | `#8A8A90` | Times, counts, meta |
| `--color-border` | `#ECECEE` | Every hairline |
| `--color-selected` | `#E9E9EC` | Selected roster row (neutral, no accent bar) |
| `--color-needs` | `#0169CC` | Needs-you / unread dot (replaces `decide`, 2026-11-28) |
| `--color-signin` | `#D83A3A` | Needs sign-in / Needs repair dots only (decision 2026-11-29) |
| ~~`--color-decide`~~ ~~`--color-done`~~ | retired | Red / green state colours dropped 2026-11-28. Do not use `#E5484D` or `#1A9E5C` for needs-you, failed, or done |
| `--font-sans` | Noto Sans KR (Inter fallback) | UI |
| `--font-mono` | Geist Mono | Models, versions, counts |
| Type | 11 / 12 / 13 / 14 / 15 / 16 px | meta / label / row secondary / body / chat / title |
| Radius | 8 / 10 / 12 / 16 / full | control / row / card / approval card / pills, avatars |

Shadows (OpenBot rule): none in the page; a hairline + `shadow-lg` only for things that open
beside their trigger (menus, popovers); `shadow-2xl` only for dialogs.

## Avatar and provider chip

```
44 × 44 box
├─ body        40 × 40 at (0, 0)   shape + two eyes; the bot's own color
├─ needs dot   10 × 10 at (32, 2)  needs blue (#0169CC), 2px ring in the surface color
├─ chip        20 × 20 at (24, 24) white disc, 2px ring in the surface color, real provider mark
│              12px (Codex, Claude), 13px (Antigravity), 10–11px (Pi, OpenCode)
└─ ring        28 × 28 at (20, 20) only while working; track #DCDCE0, arc ink, 1.2s per turn
```

- Provider marks are lifted from the GOAT codebase (`@goat2/provider-icons`), never redrawn.
- A provider that needs sign-in or repair shows a red `#D83A3A` status dot on the chip (8px, 2px ring), not the needs-you blue.
- The roster shows the chip only: no version, no machine. Composer: chip + model on desktop, a
  round chip-only button on mobile. There is no runtime bar.
- Overview → Runtime: CLI + version, model + effort, machine, account, access, workspace.

## Folding

| Surface | Folded | Open |
|---|---|---|
| Roster | Avatar rail (dot and chip stay) | Name, status, last line |
| Worker thread | Not in the chat. A row in Overview → Threads (title, machine, state) | Right panel: back to Overview, title, state · steps · time, runtime line, key steps ("Show all N steps"), evidence card, sub-runs. Full coding view from there |
| Overview | Hidden | Sections fold one by one; empty sections are not drawn; max 3 rows then "See all" |

## Copy

English UI. Short, plain, verb first on buttons ("Merge #7712", "Not now"). A blocked state says
the exact ask ("Needs a Luma login code. Check your phone.").

## Before adding something

- [ ] Uses tokens only, and an existing primitive variant
- [ ] Shows which CLI ran it (chip) if it shows a run
- [ ] State is readable without color (glyph or label)
- [ ] Has a reduced-motion version (see MOTION.md)
- [ ] Empty, loading and error states named
