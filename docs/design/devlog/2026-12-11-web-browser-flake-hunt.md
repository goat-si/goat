# Web browser flake hunt

## Baseline and evidence

Baseline: `98e812109617c6062d5fc239b0f620223381e074`. CI jobs 148474520826 and 148703467251 reported a strict label collision in `apps/web/src/v1/seam/goat2/files/V1FilesSurface.browser.test.tsx`: the file tree item and editor share `a.txt`.

CI job 148937990135 reported a detached frame at the CheckLog click. Its log has unresolved `use-sync-external-store/shim` optimizer includes but no re-optimization or reload message; the cause of detachment is unproven. Do not infer that the unresolved includes caused it.

CI job 149188852735 reports 151 frames in each five-second swarm scenario and 5 and 28 timeline renders. Its render diagnostics show `ThreadColumn` origins; the sidebar failure identifies `SortableThreadRow` context updates. The swarm test uses real timers and requestAnimationFrame; the sidebar test uses real frames, a quiet interval and the wall-clock minute. These observations do not prove which updates are extraneous or justify weakening the budgets.

## Change and verification

The file test uses textbox-role locators for both editor clicks, and waits for the `a.txt` tree item in the save scenario to exercise the shared label. The existing capability and write assertions remain.

NOT RUN: 20 runs under all-core load; the lane host was already busy with other work. NOT RUN: deterministic performance-test fixes and a proven CheckLog root cause; these remain open.

Observed locally: `pnpm --filter @goat2/web test:browser src/v1/seam/goat2/files/V1FilesSurface.browser.test.tsx` passed 22/22 on the changed source. `pnpm --filter @goat2/web typecheck` exited 0. With the old click restored temporarily and the tree item explicitly visible, the two save cases still passed locally; this did not reproduce the CI failure. `git diff --check` passed.

NOT RUN: touched-file lint; neither the web package nor the root declares a lint script or lint configuration.
