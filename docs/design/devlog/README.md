# Engineering devlog

This directory is the engineering memory of GOAT 2's internal maintainers, lanes and agents. An
entry records what a piece of work set out to do, the evidence it started from, the decisions it
made, the branches and commits that carry it, the proofs it ran and what is still open, so the next
lane or session can resume from evidence instead of from a chat transcript.

Internal agents and lanes running `$loop` create or update an entry while they work (rule in
[AGENTS.md](../../../AGENTS.md)). External contributors do not need to write devlogs: follow
[CONTRIBUTING.md](../../../CONTRIBUTING.md) and open pull requests as usual.

## Naming

One file per topic, named `YYYY-MM-DD-<topic>.md` with the date the topic was opened and a short
lowercase, hyphenated topic (for example `2026-12-07-device-physical-ios-android-preview.md`).
Later work on the same topic updates that entry with dated notes; it does not start a new file.

Most entries older than #7924 (2026-12-30) were retired there. Read one with
`git show 1ad71be510c:docs/design/devlog/<file>`.

## What an entry may contain

- Repository-relative paths and links only, with `path:line` pinned to a named commit.
- Full or abbreviated commit SHAs for every baseline, branch tip and landed squash.
- Each claim labelled by its source: observed now (command and result), reported (by whom, when),
  or inferred from reading code. A branch tip is not proof that a fix landed.
- A `NOT RUN:` line for every check that did not run.

Never put local absolute paths, home directories, private machine names, device identifiers
(UDIDs, serial numbers), credentials, tokens, pairing links, attachment IDs or transcript excerpts
in an entry.

## Template

```markdown
# <Topic>

## Goal
What done looks like, in user-visible terms.

## Baseline & Audit Evidence
Baseline commit, date, evidence inventory (observed / reported / inferred), path:line findings.

## Decisions
Each decision, who made it and why.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |

## Verification Proofs
Command -> result, on which commit. NOT RUN: <checks>.

## Open Gaps
What remains, ordered by severity, with the next step for each.
```
