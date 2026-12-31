# Number shortcuts in Threads (#8099)

## Reproduction and decision

The report describes Cmd+1 and Cmd+2 working in Bots and failing in Threads on macOS.
The affected files were unchanged between `ebfcb0ba2d80` and the branch base `fdf5020d2775`.
File references below are relative to `apps/web/src` at that base.

| Path | Observed behavior or decision |
| --- | --- |
| `app/Workspace.tsx:296–305` | Window keydown and forwarded desktop commands both reach the dispatcher. |
| `keybindingsStore.ts:873–887` | Web already honors the desktop digit bindings. Keep the model picker and confirmation guards. |
| `components/sidebar/SidebarThreadRow.tsx:1071,1594` | Rows use `environment:id`. The virtual list already publishes navigation keys. |
| `ui-state/sidebarJump.ts:93–95` and `ui-state/v1ShortcutsDispatch.ts:149–150,627–638` | Looking for `::` left the environment prefix on local IDs, so the card lookup dropped them. Bots use their own order. |

GOAT 1 at `bd37d35b333b` indexes the ordered thread keys in `components/Sidebar.tsx:2700–2722`.
On `fix/threads-cmd-number-jump-8099`, `bcec51243f3` converts scoped IDs, routes search through the
same action as Enter, and accepts digits from the preview and Threads panels. Visible Spaces keep
the first slots. Review identified two collapsed-list cases. `749d35a74c5` uses the shared sort
functions and keeps explicitly reopened threads above the settled shelf. A second review of
`7fc9c8644d1` found that a manually grouped child could take a root slot after hiding the sidebar.
The regression reproduced with a reopened child above an older root. The shortcut now uses the
sidebar's existing group fold, expansion state and page limits for related rows.
Review of `1e89245ee5a` exposed two more cases. A hidden worker could launch a child that was
counted separately, and a missing remote launcher could be mistaken for a local one. Both failed
in `ui-state/shortcuts.identity.test.ts`. The fix keeps the hidden owner chain available to the
shared fold and passes the local node ID that the visible list uses.
On `74ba2b4041c`, two assertions found an empty list while a delegated task was running or a
folded descendant needed approval. The shortcut now includes background work in the parent's
priority and passes child requests into the same fold as the visible sidebar.
With a project filter on `0c84b580a68`, the waiting parent still disappeared before ranking.
The scope check now runs after resolving active background work and before grouping. The test
also checks that an unrelated idle thread stays outside the selected project.

## Verification

- Before the fix, three regression checks failed on production row keys and ordering. The review
  regression on `bcec51243f3` showed reversed same-ID pins and a missing reopened thread.
- After the group fix, focused Vitest runs passed 350 unit, 49 compiled and 80 browser cases.
  A separate nested-group check matched the first 60 rows after Show more and the first three after collapse.
  The desktop input and menu suites passed 30 cases with `node --test`.
- Web typecheck and entry bundle passed. The entry was 3,923,102 bytes raw and 1,209,312 gzip.
- In the built web demo, Cmd+1–9 selected the expected row and timeline from both the composer
  and sidebar. Also checked the timeline, details popover, filtered and empty results, a remote row,
  collapsed sidebar, Bots and Settings. The narrow drawer and split Space were checked on `bcec51243f3`.
- NOT RUN: packaged Electron and physical Windows/Linux keyboard sessions. Ctrl bindings and
  desktop guest forwarding were exercised in tests.
