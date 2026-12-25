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
Observed on this branch after merging goat2 `68d8a40444`:

- `cargo clippy --all-targets --locked -- -D warnings` for the eleven touched crates and `cargo fmt --all -- --check` pass.
- `cargo test`: goat2-host-assets, goat2-host-gateway, goat2-host-ports, goat2-host-mcp-catalog and goat2-host-ws in full, goat2-host-core
  `--lib`, the artifact tests of goat2-host-store, and `artifacts_share`, `artifacts_render`, `artifacts_ws`, `artifacts_mcp` and `admission` of
  goat2-host pass. goat2-client-core passes. goat2-contracts passes with `ExternalJobDetail.schema.json` regenerated.
- Web: typecheck, oxlint, `check:i18n`, `check:parity`, `check:ratchets` and discipline pass. 43 browser tests of artifacts (IndexedDB cap,
  eviction, two tabs, quota, sign-out, the AI bridge with the host's own bootstrap), 1,289 web unit tests in the touched areas and 4,224
  of `@goat2/client` pass.
- `e2e/artifacts-share-offline.spec.ts` (4, Light and Dark) and `e2e/artifacts-share.real.spec.ts` (1, a real host and a guest that
  comes from another site) pass.
- Entry bundle: first frame of a thread with a terminal drawer 2,955,805 B of 2,960,000 B gzip, `live-voice-session` 20,924 B of
  21,000 B. No cap, budget or allowlist changed.

## Open
- A setting for the public address (environment variable only), a share status for agents, links while the machine is offline.
- NOT RUN: a link behind a real public address, and `window.goat.ai` against a real model.


## Second merge with goat2 (`b4432d48e7`)

Two files conflicted: `artifact_render/mod.rs` (the lockdown script moved to its own module upstream, the
bridge scripts moved to `bootstrap.rs` here) and `artifacts_mcp.rs` (two new tests at the same place).
Both sides are kept, with one copy of the lockdown.

Two upstream changes also applied to code of this branch that did not conflict:

- **Google Workspace AI-transfer policy (#7355).** `window.goat.ai` sent prompts to the background model
  without asking the policy. It now asks before each call, about the exact model it will use. The artifact
  counts as holding what its chat holds, or the mark kept when the chat is gone. A refused call answers
  `google_ai_transfer_blocked`, spends nothing, and the bar says why. A test goes through the installed
  bridge of a real host with a marked chat, a clean chat, no chat, a deleted chat, and after consent.
- **Child frames in offline sandboxes (#7353).** The guest page of a share link now also renames
  declarative shadow roots, so the frame guard sees into them.

Sharing by link is a person's own action after a review and sends nothing to a model, so the policy does not
apply to it. `open_store` moved to `goat2-host-ports` to keep `goat2-host-core` below its line ceiling.
