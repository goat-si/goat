# Avoid rebuilding an unchanged native Bot feed

On `4e676e523da` a parent update could re-run mapping and diffing when no row inputs had changed.
GOAT 1 `bd37d35b333`, `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:785`, uses a JS list.
The native row mapper is specific to GOAT 2.

Commits `a5f564afa2a` and `33713e75ab5` retain the previous result for equivalent inputs.
The feed uses an immutable empty list on the React Native path. Live text and display labels are
compared by value. Changed words or a different time formatter invalidate both the held window and
the item cache. The next token can continue through the original tail path. Native batches,
acknowledgements, scroll anchoring and unread rules are unchanged.

Two regressions reproduced repeated work. With 3,001 rows, three unrelated renders in each of the
idle and streaming states now read no item, parse no reply and send no batch. The next token sends
one append. Two further tests caught stale words and times for unchanged item identities. Both pass,
including the Korean label change. The six-suite follow-up passed 106 tests.

The source branch's compiled React profiler on V8 measured these ranges over three runs with
300 deltas and a 10,863-character reply, before the final label fix.

| Update | Before, ms | After, ms |
| --- | ---: | ---: |
| Text delta | 0.255–0.343 | 0.211–0.246 |
| Unrelated render while streaming | 0.148–0.199 | 0.081–0.088 |
| Unrelated render while idle | 0.817–1.128 | 0.063–0.069 |

The later label check cost a small amount on an unchanged delta. Mapper-only V8 timing moved
from 3.45–3.57 to 3.66–4.39 microseconds. These numbers do not establish device frame times.

NOT RUN: physical-device streaming or a live provider benchmark.
