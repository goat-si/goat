# 2026-12-12 Memory v3: personal-assistant memory

Design: [docs/design/memory-v3-personal-assistant.md](../memory-v3-personal-assistant.md). Base `origin/goat2`
`ed016bc5e4`. Class C4 (public tool schema, new settings, external folder access). Merge freeze: PR stays open.

## Plan (cycle 1, docs first)

Units, in order: (1) layout + classifier + remember routing in `goat2-memory`; (2) external index in
`goat2-memory`; (3) contracts, settings, commands, host wiring; (4) dreaming + recall in `goat2-host-memory`;
(5) web and mobile UI; (6) gates, review, PR.

## Progress

- Plan written.
- A-gate (Terra, high) round 1: FAIL with 4 P1 + 2 P2. Amended the plan: symlink swap check on the open
  handle (device/inode), deny policy on every walked folder and file, forget covers the new folders and
  the external cache, registry moved out of `HostSettings` into a host-private file changed only by the four
  commands, recall neutralizes external labels and paths, bot-private taxonomy pages are single pages.
- A-gate round 2 (final): the four P1s closed; one new P1 (Windows length/mtime check is swappable).
  Amended: non-Unix hosts refuse external folders (`external_sources_unsupported`). Classifier order puts
  tasks first so a dated commitment that names a known person lands in `tasks/`.
