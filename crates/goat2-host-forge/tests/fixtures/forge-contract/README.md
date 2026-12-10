# Forge contract fixtures

Recorded helper exchanges for the native forge providers (Forge-to-Rust Track B). Each provider lane
adds files under its own folder (`github/`, `gitlab/`, `azure-devops/`, `bitbucket/`, `forgejo/`,
`gitcafe/`, `cursor-origin/`) and replays them with `run_contract` in
`crates/goat2-host-forge/src/forge/native/replay.rs`, which documents the format.

Fixtures never hold a real secret: write `{{token}}` for the token and `{{origin}}` for the server
origin. The loader refuses anything that looks like a live GitHub, GitLab or Bitbucket token.
