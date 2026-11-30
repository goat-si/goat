# P3-G live forge checks (owner / lane G relay)

Run these on a machine with GitHub credentials after the corresponding P3-G slice has merged. The
Linux implementation lane has no GitHub token; its fake-provider and process tests do not prove
these live behaviours. Use a disposable repository and branch. Record the GOAT 2 commit, forge host,
CLI versions and PR URL with each result. Never paste a credential or a credential-bearing URL into
the report.

## GitHub acceptance (S12)

1. Open Source control settings. GitHub reports the actual `gh auth` state; GitLab reports its token
   state. With `gh` absent or signed out, the UI shows the install/sign-in requirement and no forge
   request loop starts.
2. In a worktree thread with a clean, pushed base, make one file change and choose Commit. Confirm
   the commit is created on the thread's branch, with no mutation of another worktree.
3. Choose Push, then Create PR. Confirm the branch is pushed to the intended `pushRemote`/fork and
   the PR targets the intended upstream base. The thread's PR chip appears within 10 seconds of the
   successful push/create response.
4. Open the chip. Summary, Guide, Timeline and Code show the same PR data as v1. The Code tab uses
   P3-D's diff path; it does not start a second diff worker or renderer.
5. Open the PR list and filter it. Trigger more than one identical read and confirm the host makes
   one provider call. List results may be served for 30 seconds, detail for 60 seconds and checks
   for 15 seconds; a merged detail may be served for 10 minutes. Closing every PR/list surface stops
   refresh activity. An app restart with no PR surface open makes zero forge requests.
6. Add a review comment and submit a review. Change labels and reviewers where the test account may
   do so. Re-read after each write. For a simulated ambiguous write disconnect, confirm GOAT re-reads
   and reports the observed state rather than automatically sending the write again.
7. Confirm Merge, Close and provider actions from both the panel and agent MCP tools only open a
   composer-dock decision. No request reaches GitHub before the matching decision is approved; a
   stale, reused or mismatched decision id is refused. Cancel leaves the PR unchanged.
8. Let a check fail and then succeed. Confirm the chip and checks view refresh only while watched or
   visible, and the PR chip's state matches GitHub after the refresh.

## Credential boundary

Store a unique canary token through P3-V, then exercise a detail read, push and PR create. Search the
thread `goat.jsonl`, host/desktop logs, helper stderr, protocol error responses, screenshots and the
model-visible tool result for the canary: none may contain it. Repeat with a failing request and an
upstream-style error containing the canary; the user and model receive fixed/redacted text. Revoke
the canary after the run.

## Compatibility and recovery

- Repeat provider status and one PR read on GitHub Enterprise, a fork-based PR, and a stacked PR.
- Check clone/publish into an empty disposable repository, including SSH versus HTTPS selection.
- Stop the forge helper during a read. Only that operation fails; the host and other threads stay
  alive, the next explicit read restarts cleanly, and no partial write is retried automatically.
- Check GitLab with a token, then Forgejo/Gitea, Bitbucket, Azure DevOps and the opt-in
  GitCafe/Cursor Origin entries where accounts exist. Missing CLI requirements must be shown in
  settings without affecting GitHub.

Report each row as `PASS @ <goat2 sha>`, or file a P0/P1 finding with the exact repro. Any row not
run belongs under `NOT RUN:` in the lane result.
