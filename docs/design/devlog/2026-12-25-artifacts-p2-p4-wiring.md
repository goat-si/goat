# Artifacts P2 to P4: product wiring

## Goal
A person shares one artifact version by link and ends it, an artifact asks a model with the person's consent, and the hosted web opens
artifacts it read before while every machine is offline.

## Baseline & Audit Evidence
Baseline `2729d0ea3c` (2026-12-25), read in code:

| Layer | P2 share | P3 AI | P4 offline (web) |
|---|---|---|---|
| Core | `artifact_snapshot/published.rs`, no callers | `artifact_ai.rs`, no callers | none |
| Host service | none, and the copy kept the unredacted title | none: no consent, rate or budget | not needed |
| Wire | no frame; thread shares (`g2s1`) only | render capabilities had `storage` only | reads exist |
| Web | an unused header seam | the bridge forwarded storage only | one in-memory map per viewer |

## Decisions
- **The owning machine serves links.** The recorded design named object storage and a sandbox domain, which need owner decisions
  and a deploy. A listener with the guest routes alone gives the same guest view with nothing uploaded, and a link opens while the
  machine is online ([artifacts-publish.md](../artifacts-publish.md)). The cloud variant stays open there.
- **A listener of its own.** The plan audit showed that the host's router refuses a click from another site, and that a proxy in front
  of it would publish `/health` with the data folder. The guest listener has three routes and no credential of the host.
- **Sharing stays a person's at that machine.** No peer, phone, hosted or agent path. Agents get no share status yet.
- **The signing keys come from the gateway's open secret store.** `gateway::production` already opens it for the thread share key, so
  the pinned list of secret readers (`scripts/secret-access.tsv`) is unchanged.
- **AI needs consent per artifact, and only a tool-free launch.** Consent covers later versions, and the bar says so when one came.
- **Offline copies are plain text in IndexedDB.** The encrypted envelopes of the P4 core have no key home in a browser that would
  add protection. Sign-out deletes the database, and a write that began before it is refused inside its transaction.
- **Nothing new in the first frame.** Share, AI and offline reading are chunks of their own, and their English strings are lazy groups.

## Audits
- Plan, two rounds (Opus 5.6, high): six P1, then one. The last one, that a feed without a view never reported deletes, became
  `watchArtifactUpdates`.
- Code, one round (Opus 5.6, high) on the first commit: no P0 or P1, seven P2. All seven are fixed: the dialog names the reviewed
  version, says who can really open a link and when links do not open, a sign-out counts in every window, the guest listener bounds
  its connections, the hosted web's own machine has the offline fallback, and the phone gate of `window.goat.ai` has a test. Most P3
  are fixed, too. Left: the budget of open guest reads is shared by all guests. The fixes had no second review round.

## Proof
Observed on this branch, base `039284051d`:

- Web: typecheck, `check:i18n`, `check:parity`, discipline and oxlint pass. The unit tests of artifacts, hosted and i18n pass, and the
  43 browser tests of artifacts (IndexedDB cap, eviction, two tabs, quota, sign-out, the AI bridge with the host's own bootstrap).
- `e2e/artifacts-share-offline.spec.ts`: 4 passed, Light and Dark.
- Entry bundle: first frame of a thread with a terminal drawer 2,959,978 B of 2,960,000 B gzip (base 2,959,723 B),
  `live-voice-session` 20,927 B of 21,000 B. No cap changed.

## Open
- A setting for the public address (environment variable only), a share status for agents, links while the machine is offline.
- NOT RUN: a link behind a real public address, and `window.goat.ai` against a real model.

