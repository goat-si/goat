# Aside status reads and Antigravity failure classes

## Goal

- The Aside status check waits for a slow billing reply, shows add-on credits and the trial, and says
  whether the browser is closed or the account is signed out.
- An Antigravity turn that fails on Google's side (refused model, full model, untrusted certificate) is
  not reported as the account's used-up quota or as a dropped connection.
- A question that follows an approval or another question of the same step keeps its own request.

## Baseline & Audit Evidence

Baseline `33da927b80` (2026-12-27). Read from code and then observed with failing tests:

- `crates/goat2-aside-acp/src/cli.rs:158`: `aside usage` ended after 8 s, and
  `crates/goat2-engine-acp/src/probe_aside.rs:33` ended the whole check after 15 s.
- `crates/goat2-aside-acp/src/cli.rs`: `--account` was passed beside `ASIDE_API_TOKEN`.
- `crates/goat2-aside-acp/src/remote.rs:212`: the comment named an allowlist, but no code held one.
- `crates/goat2-engine-acp/src/usage_limit.rs`: a full model (429) paused the account as a used-up quota and
  a refused model (403) paused it for a minute.
- `crates/goat2-engine-acp/src/engine/shared_questions.rs:63`: a question id was made unique only while the
  first request was open. The key names the timeline item, so a later question replaced the answered one.
- `crates/goat2-engine-acp/src/agents/antigravity_protocol.rs:287`: a question with a repeated or empty option
  id was handled as an approval, which full access answered without the person.

## Decisions

- Remote Control gets 17 s, then the CLI 19 s; the engine's check waits 38 s, below the host's 44 s bound.
- A closed browser gives the sign-in status `unknown`; a signed-out account gives `unauthenticated`.
- A usage reply with neither a plan nor a weekly allowance no longer counts as a verified account.
- agy can write a service failure as its answer and end the prompt normally; that turn fails, without a usage limit.
- The account's own quota wins when an error names both. Words of a tool or an MCP server never count.
- Beside a service failure the account is judged only by the messages and codes of the error, its causes and its
  details. Other text in the error's data can repeat a request. A required sign-in comes before all of this.
- After a certificate failure the process is replaced, since it reads the trusted certificates once. Nothing
  is sent again by itself.
- The two folder-grant procedures are allowed for the Remote Control client. No screen calls them yet.

## Active Branches/SHAs

| Branch | Scope | Base |
|---|---|---|
| `fix/aside-acp-timeout-and-agy-recovery` | `goat2-aside-acp`, `goat2-engine-acp` | `33da927b80` |

## Verification Proofs

- `cargo test -p goat2-aside-acp -p goat2-engine-acp --locked` and
  `cargo clippy -p goat2-aside-acp -p goat2-engine-acp --all-targets --locked -- -D warnings`: pass.
- The new behaviour tests failed on the baseline and pass with the change.
- Independent read-only review (gpt-6.1-terra, xhigh). Round 1 found 3 P1 and 3 P2, round 2 found 2 P1 and 2 P2, and
  the checks of those fixes found four more P1 in how an error beside a full model is read. Each was fixed with a
  test that failed first.
- NOT RUN: a signed-in Aside or Antigravity account, macOS, Windows, the workspace test suite.

## Open Gaps

- The field names of the add-on credits and the trial follow the task's description. A reply that carries
  the credits as an object leaves them out. Next step: compare with a real reply of a paid account.
