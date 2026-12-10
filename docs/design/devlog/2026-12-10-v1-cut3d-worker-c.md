# V1 Cut 3D worker C

Base `8836d13031`. Moved search ranking, model search, composer model mentions and provider instance ID helpers into `packages/goat2-client/src/shared/`, retaining v1 re-exports and updating mobile imports. The remaining assigned modules need further audit and implementation; this is a partial slice.

Verification: client, v1 client-runtime, v1 shared and mobile typechecks passed; client suite passed 1,240 tests; three v1 helper test files passed 26 tests; `python3 scripts/v1-lift.py --check` reported 0 problems.

NOT RUN: iOS simulator proof (Linux host); full workspace typecheck (reserved for lead).
