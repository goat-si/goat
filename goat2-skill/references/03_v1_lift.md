# GOAT 1 lifts

GOAT 2 ports GOAT 1's behaviour; new code only where GOAT 1 has nothing usable or a written GOAT 2 decision differs.

- Read GOAT 1 at the pinned commit `916b5ccc1b2` (`origin/dev` of goat-si/goat) and cite `file:line @ 916b5ccc1b2`.
  Read its source, not screenshots or a running app.
- A copied or adapted file is recorded in `scripts/v1-lift.d/*.txt` with its SHA-256, and in `docs/PROVENANCE.md`.
- Editing a lifted file later: update its hash line and PROVENANCE row in the same branch.
  `python3 scripts/v1-lift.py --check` (also run by CI Repo Hygiene) fails on any drift.
- Deliberate differences from GOAT 1 are written down in `docs/parity/`.
- Every review asks what GOAT 1 does here that the change does not.
