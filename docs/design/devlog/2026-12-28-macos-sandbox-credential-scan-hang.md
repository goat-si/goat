# macOS CI: the sandbox tests never ended

## Goal

`cargo test -p goat2-sandbox` ends on every Mac, and a real sandboxed run on a Mac does not wait for a permission
prompt nobody sees. Nothing the sandbox hid before becomes visible because of the fix, except where named below.

## Baseline & Audit Evidence

Baseline `0ead223485d6`. CI run 52257667981, job 161603618100 (reported): eight tests ran past 60 seconds and the job
was cancelled after 45 minutes.

- Observed: `compile_default_policy_is_fail_closed` ran 66 seconds with 0.01 s of CPU time until it was killed.
- Observed: `opendir` on `~/Documents`, `~/Downloads` and `~/Desktop` did not return within 4 seconds each.
  `~/Library` opened. `lstat` and `realpath` on all of them returned at once.
- Cause: `add_dynamic_home_file_targets` (`crates/goat2-sandbox/src/credentials.rs:434` at the baseline, from #7616)
  opened these folders each time a policy was made. macOS holds that call until a person answers its prompt. #7628 is
  not involved.
- The same walk had no limit on Linux and Windows.
- Observed in the same CI log: four `egress_proxy` tests and one `bwrap` test failed on macOS before the hang. The
  cancelled job never listed them.

- Observed on this branch: with a long writable path, `workspace_protection_rules` made a regex past the 1024 bytes the
  profile reader takes, and the launch was refused. `tests/sandbox_exec.rs` failed on it. CI runs only `--lib` on
  macOS and did not show it.

## Decisions

- macOS: the content folders are never opened to make a policy. The Seatbelt profile denies the credential names with
  regex rules, in the home itself and at any depth of its content folders. They also hold for files made later.
- A deadline alone was rejected for macOS: the thread is inside the call, so no check between entries runs.
- Linux and Windows: depth, entries and time are limited. Granted paths are read first. A folder that was not read to
  its end is hidden whole.
- A container has no Seatbelt rules. On macOS its source folder, which the check has opened already, is searched, on a
  thread with a deadline. No complete answer means refused, and at most four such threads can be waiting.
- One string in a Seatbelt profile has to stay under 1024 bytes, so the name rule is several short conditions,
  and the workspace rule is split when its names do not fit into one.

## Known limits

- macOS: a link with a credential name in a content folder is closed, but its target under another name is no longer
  found. The old walk hid the target too. Links in the home itself are still followed.
- macOS: a person can now approve a folder in the content folders that has a credential file. The file stays closed.
- Linux and Windows: in a very large home a granted folder can be refused or partly hidden when the limits run out.

- Linux and Windows: the deadline is looked at between entries. One call that a dead network drive does not answer
  still waits, as before. The launcher must have one thread when it sets up namespaces, so it cannot scan on another.
- macOS: a container check opens its source folder first, as it did before #7616. For a source in Documents, Downloads
  or Desktop that call can wait for the person.

## Review

One independent read-only review of the first commit reported five P1 findings. Two were fixed: the number of
waiting threads had no limit, and Windows skipped a content folder written in another letter case. Two did not hold: the
name regex has 359 bytes, not 1197, and a home of `/` gives `^/`, not `^//` (now a test). The fifth, a single call
that blocks on a network drive, was there before and is listed above.

## Verification

Results are in the pull request.
