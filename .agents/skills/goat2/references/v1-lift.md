# GOAT 1 lifts

GOAT 2 ports GOAT 1's behaviour; new code only where GOAT 1 has nothing usable or a written GOAT 2 decision differs.

- Read GOAT 1 at the pinned commit `916b5ccc1b2` (`origin/dev` of goat-si/goat) and cite `file:line @ 916b5ccc1b2`.
  Read its source, not screenshots or a running app.
- Record copied or adapted GOAT 1 behaviour in `docs/PROVENANCE.md`.
- Edit lifted files in place: the web ones live in `apps/web/src` beside GOAT 2's own (Stage 3 PR-6 flattened the lift
  folder) and are listed in `apps/web/v1-lift-manifest.json`; the lifted packages are
  `packages/{contracts,shared,client-runtime,pen-protocol}`. Import by relative path or `~/` (`apps/web/src`).
- Add a new lifted or seam file to the manifest when it uses v1 Tailwind classes (postcss.config.js scans only the
  manifest) and remove an entry with its file; `node apps/web/scripts/check-web-flat.mjs` (CI Repo Hygiene) and
  `node --test apps/web/scripts/check-web-flat.test.mjs` check it.
- Deliberate differences from GOAT 1 are written down in `docs/parity/`.
- Every review asks what GOAT 1 does here that the change does not.
