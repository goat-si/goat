# Load the thread-link parser when a message needs it

On `4e676e523da`, `packages/shared/src/threadLinks.ts` constructed two Markdown parsers when it
loaded. GOAT 1 `bd37d35b333` does the same at lines 231–242. The scanner only needs a parser for
a thread link near a fence that might be indented code.

Commit `c784bb2fbff` moves both parsers to `packages/shared/src/threadLinkMarkdownParser.ts`.
The mobile Metro redirect uses the existing synchronous deferred-module pattern. The first parse
loads the implementation via the new package export. The loader itself is exempt from the redirect.
Web and desktop still resolve the implementation directly. Ordinary link scans have no new async
boundary. Opening a route with its own Markdown renderer can still load GFM.

The iOS and Android startup graph checks failed before the change and all 120 passed afterwards.
The source branch's iOS Metro export went from 3,912 to 3,808 modules reachable from the entry and
App, with entry alone still 985. This counts reachable code. Complete download size and time to
usable profiles need separate measurements. Both kinds of parse produced the expected trees, and
the shared package passed all 1,824 tests.

NOT RUN: physical-device timing. See the integrated mobile delivery record for the paired simulator
comparison, bundle loading checks and limits.
