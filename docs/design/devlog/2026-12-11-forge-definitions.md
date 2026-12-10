# Forge definitions extraction

Base: `bba00f340e`.

Plan: extract pure git and forge definitions into `@goat2/client`, retain v1 settings and brand compatibility through wrappers, switch browser runtime imports, regenerate lift metadata, and run package, parity, ratchet, and Hermes checks.

The first step copies git remote normalization and a minimal WHATWG URL adapter. The initial client suite exposed a missing runtime URL binding; binding the platform constructor corrected it.

Verification so far: `pnpm --filter @goat2/client test` passed 1,227 tests; the preflight reported 385 GB free.

NOT RUN: provider extraction verification, all v1 and forge-helper suites, workspace typecheck, ratchets, parity, lift, discipline, and Hermes checks.
