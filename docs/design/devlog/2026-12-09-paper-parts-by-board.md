# Paper parts split by board

2026-12-09. Part 3 TS graduation, slice B2. Structural split, no behavior change.

scripts/paper-parts.py still generates one parts text. Plain generation writes
apps/web/src/paper/parts/<board>.tsx (each file has an import header) and rewrites
apps/web/src/paper/parts.tsx as a barrel: export type El once, then export * from each board.
Joining strips those headers and the barrel re-export block and returns that one text byte for byte.
--check, --check-overlay, --overlay-from and --freeze read the joined text.

The pre-split apps/web/src/paper/parts.tsx (120900 bytes, sha256
fa359d29ef7be44abc0d12ff18e7cd508884130541d09cee0bebc50b47c88abc) satisfied
join(split(text)) == text. The committed board files are that split.
apps/web/src/paper/parts.test.ts checks the round trip against --print-join and --check-split.

Line counts: parts.tsx 20, parts/2R-1.tsx 847, parts/1NEM-1.tsx 591, parts/2PU-1.tsx 165,
parts/1OXX-1.tsx 90, parts/25D-0.tsx 74, parts/FF-1.tsx 38, parts/U8-1.tsx 29,
parts/12P-1.tsx 28, parts/2TLS-3.tsx 18, parts/1N65-1.tsx 18. Every paper file is at most 1000 lines.

Baselines re-keyed, totals unchanged: 28 orphan keys moved from parts.tsx to the board file that
declares the function; 21 hard-coded UI strings moved from parts.tsx to parts/2R-1.tsx (4),
parts/U8-1.tsx (4), parts/2PU-1.tsx (11, including both "New bot"), parts/1NEM-1.tsx (1) and
parts/1OXX-1.tsx (1).

file-lines-over-1000 went from 4 to 3. apps/web/src/threads/darkModeSurfaces.test.ts now reads the
barrel and the board files so the theme-token guard still sees the generated chrome.

NOT RUN: scripts/paper-parts.py --check (no GOAT2_PAPER_EXPORTS directory on this machine).
