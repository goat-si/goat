# structure/ — GOAT 2 code structure SSOT

This folder is the single source of truth for **how the GOAT 2 code is laid out and how the parts talk**.
The PRD (goat-si/goat2-design) says *what* and *why*; `structure/` says *where* and *through what*.
Code must match it. If code and `structure/` disagree, one of them is a bug: ask the owner before
changing either.

Rule above everything: lift from GOAT v1 first, from its actual source code (`docs/lanes/PART1.md`).

Owner: the design-owner Aside session (see `docs/lanes/PART1.md`). Lanes read it; they do not edit it.
Lanes propose changes with `aside session queue <owner> "[goat2_<lane> thread <id>] structure: <file> - <what/why>"`.
The owner updates it after every merge into `goat2` that changes a boundary.

| File | What |
|---|---|
| [00_map.md](00_map.md) | Every top-level folder, crate and package: purpose, owner lane, state |
| [10_processes.md](10_processes.md) | Processes, ports, data dirs, start/stop |
| [20_data.md](20_data.md) | On-disk layout and the 15 log events |
| [30_wire.md](30_wire.md) | Host ↔ UI frames, MCP, engine protocols |
| [40_deps.md](40_deps.md) | Allowed dependencies between crates/packages |
| [50_lanes.md](50_lanes.md) | Lanes, branches, worktrees, GOAT threads |
| [60_planned.md](60_planned.md) | UI shells for surfaces whose backend is later or undecided |
| [70_needs_you_dock.md](70_needs_you_dock.md) | Asks at the composer: approvals, questions (paging 1/2/3), secrets, bot decisions |
| [71_inbox.md](71_inbox.md) | What reaches the person's inbox, counts, ordering, notifications, close rules (v1 audit) |
| [72_thread_sidebar.md](72_thread_sidebar.md) | Thread-mode sidebar: Pinned + Priority, dispatched threads fold under their parent, finished work in a collapsed Threads fold |
| [90_gaps.md](90_gaps.md) | Known gaps between this structure and the code |

Last synced: stamp corrected 2026-11-29 ~18:12 KST on `bd31a7fd518` (15 log events; stale gap rows 4-5). Not a full re-audit of every structure file. Previous full pass was `387cb19` + owner decisions 2026-11-28 ~21:40 KST.
