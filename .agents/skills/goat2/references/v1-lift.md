# GOAT 1 lifts

GOAT 2 ports GOAT 1's behaviour; new code only where GOAT 1 has nothing usable or a written GOAT 2 decision differs.

- Read GOAT 1 at the pinned commit `916b5ccc1b2` (`origin/dev` of goat-si/goat) and cite `file:line @ 916b5ccc1b2`.
  Read its source, not screenshots or a running app.
- Record copied or adapted GOAT 1 behaviour in `docs/PROVENANCE.md`.
- Edit files under `apps/web/src/v1` and the lifted packages (`packages/{contracts,shared,client-runtime,pen-protocol}`) in place. Maintain `apps/web/src/v1/aliases.json`,
  `apps/web/src/v1/workspace-bridges.json`, `apps/web/src/v1/seam/npm-aliases.json` and
  `apps/web/tsconfig.v1.paths.json` by hand; the tsconfig paths must match the two alias maps.
- Run `node apps/web/scripts/check-v1-graph.mjs` (also run by CI Repo Hygiene) and
  `node --test apps/web/scripts/check-v1-graph.test.mjs` when changing the v1 graph.
- Deliberate differences from GOAT 1 are written down in `docs/parity/`.
- Every review asks what GOAT 1 does here that the change does not.
