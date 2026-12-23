# Browser snapshot rendering, in-batch DOM settle and label clicks

Base: `goat2` at `3c7479401e`. Class C4: the new batch step adds one operation to the browser relay contract.

## Plan

1. **Snapshot rows** (`crates/goat2-host-screen/src/screen/tabs/observation.rs`). `render_element_body` appends to a
   caller-owned `&mut String` through `std::fmt::Write`. `build_observation` reserves one text buffer and writes every
   row into it. Output stays byte-identical, proven by the existing snapshot tests and a parity test against the
   previous renderer kept in the test module. Strings that the stored observation must own are still allocated.
2. **`dom_settle`** (allowed inside `tab_batch` only).
   - Arguments: `quietMs` 80 (20..=1000), `noisyCeilingMs` 600 (50..=5000), `timeoutMs` 1500 (50..=10000). Unknown
     keys and a `quietMs` above the effective ceiling are refused before step 0.
   - The page script waits for the document to be parsed, then for `quietMs` without a DOM mutation, then confirms on
     one animation frame (a timer stands in when the page is hidden). It writes nothing to the page and disconnects
     its observer on every exit.
   - Result: `{ status, settled, elapsedMs, mutations }` with status `settled`, `noisy` (still changing at the
     ceiling) or `timeout`. `noisy` and `timeout` are answers, so the batch goes on. Counts only, never page text.
   - Every wait is cut to the time left before the step deadline. A document replaced mid-wait is watched again within
     the same `timeoutMs`.
   - The step travels as its own relay operation, so a desktop that does not know it answers `unsupported_op`.
     This needs `goat2-contracts`, its generated files and the exhaustive method matches.
3. **Label hit targets**. The desktop click probe returns `via_label` when the hit lies in a `<label>` whose control is
   the target checkbox or radio, unless interactive content inside the label would take the click. A left click
   accepts it. Other buttons still read `occluded` there, because a label forwards only the left click.
4. **Retry ladder** `[0, 20, 100, 100, 500]` ms, the last delay repeating until `timeoutMs` ends. It replaces the fixed
   polls of `click` and `hover` on both engines. With `timeoutMs`, a target covered in place is probed again on the
   ladder before the refusal. Nothing is sent during that wait. Without `timeoutMs` the refusal stays immediate.
5. **Skills**: `builtin/guides.rs` and `references/workflows.md` describe the step and the label rule.

The direct browser engine has no pointer-interception check, so a covered checkbox already clicks through its label
there. Adding a new refusal to that engine is outside this change. A Chrome test records the label behaviour.

## Plan audit

An independent reviewer read the plan against the code: 0 P0, 3 P1, 10 P2. Changes to the plan:

- P1, the cell maps batch step names through its own closed list, so `prelude.js` needs the step too. It stays out of
  the raw method list and of `TabMethod::route`, which would make it callable outside a batch.
- P1, an open JavaScript dialog blocks page scripts. `dom_settle` is refused (`unavailable`) when a dialog is open or
  opens during the wait, and on the desktop one timer covers the session, the context and the script.
- P1, waiting for a cover to go away changes the page, which could make a click without effect read `confirmed`. That wait
  now ends before the state is read that the click is compared with.
- One end time covers every wait of a request. The label rule is exact: nearest label, its control is the target, the
  target is enabled, and nothing interactive lies between the hit and the label. Open shadow roots are watched.
  `status` and `settled` survive compaction of a large batch reply.
- Limits kept: a target covered only after the scroll is refused at once, the one repeated click of `{ checked }` has no
  hit test (as before), and closed shadow roots and frames are not watched. Clicks without `timeoutMs` do not retry.

## Verification

Recorded when the checks have run.
