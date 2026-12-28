# Host skills across harnesses

## Goal

An agent in any thread can name the skills a person already has for another coding harness, and the
listing says where each one comes from. Reading those folders is safe against hostile files and
respects untrusted workspaces.

## Baseline & Audit Evidence

Base `f034b938b15502e2d35e9222d011effbb01b66aa` (the contract change for harness fields, which contains
`84ef468db8`). Observed there with new tests in `crates/goat2-host-skills/src/skills/harness_tests.rs`:
14 of 16 failed. Two of them were security defects of the base:

- A pipe in place of a settings file stopped a listing for good (`plugins.rs:104`).
- A settings file over the limit was cut and the first part was used as the whole (`plugins.rs:106`).

Paths and variables of the harnesses were reported by the coordinating thread as verified against the
installed programs. Public documentation confirmed Antigravity's folders and `skills.json` and Codex's
repository, personal and `/etc` folders. It does not list `CODEX_HOME`, the Windows `ProgramData` folder
or Claude Code's managed skill folder as skill locations.

## Decisions

- `skill_source_for_driver` returns `ActiveHarness` (source and harness id). `goat2-host-core` passes the
  value through, so its source stays as it was.
- A harness without its own source travels as `agents` with a harness id.
- Variables and administrator folders count only for the home folder of the host process. Another home
  sees only its own files.
- Parents are searched only inside a repository whose `.git` is at most 8 folders above, and never at or
  above the home folder.
- A person's own settings file may be a link, because dotfile managers make them. The file it leads to
  is opened without following links. Files of workspaces and plugins may not be links.
- Settings or a manifest that cannot be read whole switch nothing on.
- A name loads the skill it is listed by, and a folder name counts only after that. GOAT's own folder
  keeps its place for a bare name: after the workspace, before the harnesses. A harness skill of the
  same name as a GOAT skill is therefore listed but loses the bare name, as before.
- Sessions are given whole skill folders. A folder that a manifest names must hold a skill and may not
  contain the home folder. One registered skill is given as its own folder.
- Copilot's `config.json` also holds sign-in data and is not opened, so a plugin switched off only there
  stays listed.
- A missing folder is watched for only in the workspace itself, for GOAT, for `~/.agents/skills` and for
  the thread's own harness. Others are looked for at each listing.

## Verification Proofs

The delivery report and the pull request body record the final commit and its gates.

Observed on this Linux machine: the `goat2-host-ws` test
`only_the_paired_phone_that_used_the_code_connects_and_removing_it_hangs_up` fails at
`phone_android_bridge_tests.rs:175` on the change and on the untouched base.

NOT RUN: Windows and macOS builds and runtime checks, a packaged app, a live session of each harness.

## Open Gaps

1. `commands::list_static_commands` has no production caller. The provider rows are built in
   `goat2-host-engines` and `goat2-host-core`, outside this change.
2. The host passes `acpRegistry` without the agent id, so Devin, Copilot, OMP and Kimi threads do not put
   their own folders first yet. `acpRegistry:<agentId>` is understood when it is passed.
3. A skill left out by `skills.json` or by Aside's own flags is not listed or loaded by GOAT, but its file
   stays readable in the folder a session gets.
4. A harness home set for one provider instance is not followed, only the host process' variables.
