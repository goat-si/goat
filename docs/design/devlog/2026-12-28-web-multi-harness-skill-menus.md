# Skill menus for every harness

## Goal
The `$`, `@` and `/` menus work the same for every harness, not only Antigravity, Codex and Claude: a thread's own skills come
first, every other harness has its own group, and two harnesses with a skill of the same name keep both rows.

## Baseline & Audit Evidence
Baseline `072c9ac5de`, 2026-12-28.

- `apps/web/src/composer/mentionSections.ts` keyed skills by `(source, name)`. A harness without its own source kind sends
  `agents` plus `harnessId` (#7642), so the second of two such skills was lost.
- `skillRanking.ts` listed three harnesses. Skills of the others counted as shared and showed in every thread.
- A registry thread hands the composer the driver `acpRegistry`, which names no harness. `ThreadColumn.tsx` and `BotChat.tsx`
  are outside this lane.
- The demo host (`apps/web/src/host/fake-host/commands-start.ts`) lists one skill per slug. `goat2-host` does not.

## Decisions
- `skillHarness.ts` answers which place a skill belongs to. Labels and marks come from the provider tables. An unknown harness
  reads as its id in words, with the neutral provider glyph.
- Row ids stay as they were for the sources that existed, because pins and pick counts are stored under them. Only a harness
  carried by `agents` (or a workspace skill that names one) gets `@<harness>` in its id.
- Order in a thread: workspace and GOAT, the thread's harness with its plugins, shared (`.agents`), built-in. Other harnesses
  are sorted by name.
- `alsoIn: ["agents"]` next to a carried harness id does not mean the shared folder. A host that means it too puts `agents` in
  `alsoInHarnesses`.
- The agent of a registry thread comes from the instance on its card, else from its last session. A new thread knows it only when
  its skills name one harness or there is one registry agent.
- In `/`, a skill of the thread replaces the command of that name. A skill of another harness never does: the thread's own
  command stays and that skill row is left out.

## Open Gaps
- A new thread with several registry agents has no section for its harness. `ThreadColumn.tsx` knows the instance and could pass it.
- `mergeDuplicateSkillEntry` in `packages/goat2-client/src/composerCatalogRpc.ts` gives a shared skill the harness of a second
  entry with the same `realpath`, so a `.agents` skill linked into one harness can read as that harness's own.
- Copilot and Kimi have no mark in `@goat2/provider-icons`.
