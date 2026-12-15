# Follow a replaced supervisor during a pending presence report

On `4e676e523da`, reinstalling a registry entry for the same primary could close the supervisor
while its reporter waited for the first session. The environment ID stayed the same. No fresh
report was scheduled. GOAT 1 `bd37d35b333`, `apps/mobile/src/connection/background-activity.ts:119–130`,
rechecked presence periodically. GOAT 2 avoids periodic reporting.

Commit `e8617611780` also observes the selected entry while waiting. Only a new entry reference can
trigger another lookup under the registry lock. The same 15-second deadline bounds the session
wait and all replacements. The report still checks current primary and app state. It opens no
connection and skips Pen-only and offline targets. The initial shared identity read precedes this
deadline. A hung identity read can still block presence on a supported non-Pen target.

Two tests failed before the fix and the updated file passed all 22 cases three times. The wider
six-file run passed 57 checks, including no idle reports over two simulated minutes.

NOT RUN: physical handover or a delivery guarantee for sessions that appear after the deadline.
