# Live skills and commands of Pi, OmO, MHC, Muse, Codex and Claude

## Goal

The composer lists the skills and slash commands each engine really has, named after the harness that found them.
Adapter crates only: `goat2-engine-sdk`, `goat2-engine-codex` and `goat2-engine-claude`. `crates/goat2-host-core/src` and
`Cargo.lock` are unchanged. Based on `f034b938b1`.

## Baseline & Audit Evidence

- Observed: the machine probe of Pi, OmO and MHC reported no skills, and MHC reported no slash commands.
- Observed: a typed `/goal <objective>` reached Muse as prompt text. Only pause, resume and clear from GOAT's goal
  controls used Muse's goal methods.
- Observed, Codex CLI 0.180.0 in an empty home: `skills/list` sends `pluginId` (`<plugin>@<marketplace>`), and
  `plugin/list` names the plugin of that id. It sends nothing about implicit invocation, also for a skill whose
  `agents/openai.yaml` turns it off.
- Reported: Muse documents the fields of `muse skills list --json` without a versioned schema
  ([Skills](https://meta-models.github.io/muse-code-sdk/1.4/guides/extend/skills/)). `skill/changed` and
  `plugin/changed` tell a client to read `skill/list` again (types of `@muse-code/sdk` 1.4.6).

## Decisions

- **Trust comes from the host.** `workspace_policy` lives in `goat2-host-kit` (layer 1) and the engines are layer 0, so
  the host hands each engine a `WorkspaceTrust`. Without one, what is new here stays off: Claude's parent folders and
  Muse's project skills. The session folder's own `.claude/skills` stays listed then, as before, and goes once the host
  calls the workspace untrusted. Each crate has its own small type, since a shared one would change `goat2-engine-api`.
- **Claude** reads `.claude/skills` of up to eight parents, to the repository root and never the home folder or above it.
  Outside a repository there is no walk: a parent can belong to somebody else. A linked folder has the parents of the real
  one, where Claude runs. An untrusted project also loses its
  settings files and the plugins installed for it.
- **Muse** runs in a system folder no project is in instead of an untrusted one for this, without `--trust-workspace`, and rows of a project or of a
  scope this build does not know are left out. A list that cannot be read says nothing: the host keeps what it shows.
  A session with several folders shows project skills only when all of them are trusted, since a row does not name its folder.
- **`/goal` on Muse** goes out as `goal/set`, `goal/resume`, `goal/pause` or `goal/clear`, so the command it advertises works.
- **A stop during a goal command** waits for the answer to a change that Muse already has. Otherwise the next command could
  overtake it.
- **Codex**: "never pick this skill by itself" becomes `userInvocationOnly`. `userInvocable: false` would hide it from the
  person. Plugin names come from local marketplaces only, within 3 seconds, and else from the plugin id.

## Active Branches/SHAs

| Branch | Scope | Base |
|---|---|---|
| `feat/engine-sdk-codex-claude-skills-commands-parity` | The three crates above | `f034b938b1` (2026-12-28) |

## Verification Proofs

Linux x64.

- Failed before, pass after: the tests of `tests/pi_probe_catalog.rs`, `muse/msp_tests/skills.rs`, the three `/goal` tests of
  `muse/msp_tests/goals.rs`, `tests/plugin_skills.rs` (all but its schema check) and five of `tests/skill_ancestors.rs`. The
  other three there pin limits that already held.
- Real Codex CLI 0.180.0 in an empty home: the workspace probe gave each skill its harness and the plugin's skill its plugin.
- Independent review (`gpt-6.1-terra`, xhigh), round 1 on `b8e37d7766`: 0 P0, 7 P1, 1 P2. Each got a test that failed first, then
  the fix: the folder Muse runs in, trust in every folder of a session, secrets and private homes in Muse's list, settings of an
  untrusted repository root, a taken-over wake turn stopped twice, a stop during a goal command, a Pi answer without a list, and
  the parents of a linked folder.
- Round 2 on `3faed4b739`: 0 P0, 3 P1, each again with a test that failed first: the temporary folder can itself be in an untrusted
  project, credentials in a skill's text that no variable holds, and a stopped goal change that could land after the next command.
  The fixes of round 2 were not reviewed again (two rounds at most).
- The 18 Muse skill and goal tests passed 50 runs in a row with four busy loops on four cores.
- NOT RUN: a real Muse, Pi, OmO, MHC or Claude Code, macOS, Windows, CI.

## Open Gaps

- `goat2-host-engines` has to pass `workspace_policy::for_path` to the Claude launch options and the Muse factory (lane SP-3a).
  Until then the parent folders and Muse's project skills are not listed.
- A goal that opens a new Muse thread runs without GOAT's instructions: no goal method carries them, so they wait for
  the next prompt.
- A Muse session still starts with `--trust-workspace` in every folder, as before. The host's policy does not change that.
- Skills that a Muse session reports after a change have no file path: `skill/list` does not send one.
