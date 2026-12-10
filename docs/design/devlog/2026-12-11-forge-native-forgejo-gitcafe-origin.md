# Forge-to-Rust Track B Step 5: native Forgejo/Gitea, GitCafe and Cursor Origin (2026-12-11)

Branch `goat/c9928cac` from `origin/goat2` @ `b38b62cf7e`. Class C3 (new native backends behind the
`GOAT2_FORGE_NATIVE` seam of #5131; default behavior unchanged, helper stays the default).

## Goal

Answer every helper RPC the Forgejo/Gitea, GitCafe and Cursor Origin drivers serve from Rust when
`GOAT2_FORGE_NATIVE` names `forgejo`, `gitcafe`, `cursor-origin` (the seam's slug) or `all`.

## Research

- Helper drivers: `apps/forge-helper/src/drivers/{forgejo,gitcafe,cursor-origin,gitea-branch}.ts` wrap
  the pinned v1 providers (`packages/v1/source-control-{forgejo,gitcafe,cursor-origin}/src/server/`)
  plus shared glue (`drivers/pr-reads.ts`, `drivers/provider-writes.ts`, `drivers/mapping.ts`,
  `list-cursor.ts`, `diff-frame.ts`, `checkout-info.ts`, `pr-writes.ts`, `server.ts`).
- In the admitted path all three are plain HTTP: Forgejo `{origin}/api/v1` with `Authorization: token`
  (`ForgejoCli.ts` `api`/`requestFj`), GitCafe `https://{git.cafe|staging.git.cafe}/api`
  (`GitCafeApi.ts`), Cursor Origin `https://api.cursor.com/v1/origin` with a bearer token
  (`OriginCli.ts` `api`). The only process is Origin's `origin --version` status probe.
- Methods the helper serves for these kinds (`registry.ts`, `server.ts`): `pr.get`, `pr.detail`,
  `forge.providers` (and the Forgejo token account check built on it), `pr.checkout_info`,
  `pr.timeline`, `pr.diff`, `pr.diff_file_contents`, `pr.list` (Forgejo only, with the
  `head:<branch>` discovery) and the provider-independent writes of `runProviderWrite`. Everything
  else (`pr.activity`, `pr.search`, `repository.parent`, `issue.*`, check logs, workflow runs,
  deployments, viewed files, `quota.spend`, assignees, milestones, base candidates, watch
  fingerprints, file viewed) is `unavailable` for these kinds in the helper and stays so.

## Plan

- `native/providers/v1_bridge.rs` (+ `v1_bridge/`): the `V1Provider` trait (Rust form of the v1
  `PullRequestProviderApi` members used here, answering the same JSON), `Call` (fence checked before
  every upstream request, credential-scoped), `ClientPool`, and the helper glue ported once:
  mapping, list cursor, reads, writes, diff framing, answer validation.
- `native/providers/{forgejo,gitcafe,cursor_origin}/`: one port per v1 provider.
- Parity: a TS recorder runs the real helper drivers against canned upstream answers (stubbed
  `fetch`) and writes contract fixtures (`tests/fixtures/forge-contract/<provider>/`); Rust replay
  tests run the native backends on the same exchanges and require the same answer.

## Known divergences forced by the shared seam (documented, not hidden)

- `ForgeHttpClient` never follows redirects (#5131 rule 1). The helper re-sent Forgejo API requests
  across same-origin renamed-repository redirects; natively such a request fails as `transport`.
- A credential-scoped `forge.providers` read is routed by the credential's provider, so the native
  backend answers its own provider's status only; the helper listed every kind.

