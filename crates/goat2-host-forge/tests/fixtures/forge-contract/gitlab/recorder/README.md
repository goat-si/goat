# GitLab contract recorder

From the repository root, after `bash scripts/disk-preflight.sh` and `pnpm install --frozen-lockfile`:

```sh
node --import ./packages/v1/shared/src/testing/gitEnv.setup.ts --import ./apps/forge-helper/test/support/v1Hooks.ts crates/goat2-host-forge/tests/fixtures/forge-contract/gitlab/recorder/record.ts [scenario-name ...]
```

Without names it records every JSON file in `../scenarios/`. Names must match their filename. Each scenario contains `name`, `rpc: { method, params }`, optional `credential`, and `exchanges`. Params contain the wire parameters other than `cwd` and `credential`; `repository` determines the only remote of a temporary Git checkout. The origin is `https://gitlab.example.test`. Use synthetic data only. By default the credential is Alice with the synthetic token `synthetic-token-1`; set `credential.value` to another `synthetic-...` token, or set `credential.source` to `glab-cli` to resolve the identity through the helper's real `credential.gitlab_cli` RPC. The latter consumes the matching `user` exchange.

An exchange is `{ request: { method, path, json? }, response: { status, json? | body?, headers? } }`. Paths omit `/api/v4/` for REST (include the exact query string), or are `graphql`; GraphQL is a POST with its full JSON query and variables. Response headers are `[name, value]` pairs. Use realistic upstream payloads and never put credentials into a request header. The matcher compares method, exact path and query, and JSON body, consuming the first matching unused exchange. Unexpected requests and unused exchanges fail the recording, including when the helper catches an upstream error. Exchanges are written in the scenario order (the helper runs glab children concurrently, so arrival order varies); the Rust replay in providers/gitlab/testkit.rs matches requests regardless of order.

The output removes `cwd` and the credential, replaces the test origin, host, and synthetic token with `{{origin}}`, `{{host}}`, and `{{token}}`, and replaces result `syncedAt` values with `{{syncedAt}}`. Inspect the resulting wire answer as well as the exchanges: recording an error is valid, but may not be the scenario you intended.

The fake implements the redirect probe, version, config, auth token and `api`. Its HTTP error output follows the historical glab CLI source: [`commands/api/api.go:299-305,322-335`](https://github.com/profclems/glab/blob/trunk/commands/api/api.go#L299-L335) and [`:510-558`](https://github.com/profclems/glab/blob/trunk/commands/api/api.go#L510-L558): body on stdout, `glab: <message> (HTTP <status>)` or `glab: HTTP <status>` on stderr, and exit 1. This is a historical public mirror; current gitlab.com source could not be verified from this environment.
