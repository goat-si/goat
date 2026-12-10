# Forge definitions extraction

Base: `bba00f340e`.

Plan: extract pure git and forge definitions into `@goat2/client`, retain v1 settings and brand compatibility through wrappers, switch browser runtime imports, regenerate lift metadata, and run package, parity, ratchet, and Hermes checks.

The first step copies git remote normalization and a minimal WHATWG URL adapter. The initial client suite exposed a missing runtime URL binding; binding the platform constructor corrected it.

The preflight reported 385 GB free.

The browser runtime and link dialog now use the pure registry. V1 providers retain their settings and branded kinds via compatibility wrappers. The v1 and GOAT 2 action unions differ: GOAT 2 has additional actions, so the v1 wrapper keeps its narrower action set type. The helper's loader needs a direct `@goat2/client` dependency and the lift generator retains its package aliases explicitly.

Checks: client tests passed 1,343; v1 core passed 84; v1 GitHub 482, GitLab 316, Bitbucket 114, Forgejo 100, GitCafe 126, Azure DevOps 187, Cursor Origin 9; client-runtime 5,213; Hermes safety 4; parity passed; ratchets passed with client impure imports 0/0; lift check passed with 0 problems. `pnpm --filter @goat2/forge-helper check:v1` passed. Initial full helper tests failed on the missing loader dependency and were interrupted; the rerun passed 238 and 325 tests with no failures or skips. Initial workspace typechecks found wrapper typing errors; the final `pnpm -r typecheck` rerun passed.

`node scripts/check-discipline.ts origin/goat2 HEAD` reported 0 findings before the final documentation update.

NOT RUN: simulator UI proof (no mobile production UI files changed).
