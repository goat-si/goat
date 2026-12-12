# Remote thread dispatch and composer Escape

## Baseline and decisions

The reports #5697 and #5683 used nightly `41e5670357fa`. The fix work started
from `65621485a32b`.

- `apps/web/src/newThreadMachines.ts` bases remote availability on a live
  fleet feed and online machine status. Cached workload values do not describe
  the current load, so the picker omits them. Selecting a peer uses the normal
  machine options request.
- `apps/web/src/composer/ComposerPromptEditor.tsx` lets unclaimed bare Escape
  reach the workspace shortcut before ProseMirror's default key handler can
  prevent it. The trigger menu and composing keys retain priority. A focused
  thread composer uses the same Stop action as its visible button, so it can
  stop a run even when the sidebar card has not caught up with the run feed.
- The main composer's `/side` draft can show Send while the main turn is
running. Stop availability follows the run, so Escape still stops it.
- Updated through `868bcae59b7c` after #5732 fixed the host-core budget.
  Restored the original Stop comment so the PR only changes web behavior.

## Verification

- Linux Chromium showed the cached online peer selectable with remote projects
  and models loaded on selection. An offline peer sent no options request.
- Linux Chromium showed the Stop button with an idle card at seq 2 and a
  running feed at seq 3. Slash-menu Escape and Chromium composition Escape
  sent no stops. One plain Escape sent one stop and the run ended as
  interrupted.
- The `/side` draft regression reproduced before the correction. After it,
  124 focused web tests passed and web typecheck passed.
- After the base update, 124 focused web tests, 15 Chromium tests, typecheck,
  discipline and ratchets passed. The host-core source count was 119678 / 119810.
- NOT RUN: macOS desktop, native IME candidate UI, or a real headless
  Tailscale/Pen pair with Claude. Browser flows used an isolated fake host.
