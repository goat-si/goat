# ACP sessions: requests that outlive a process, one desktop, native subagents

Base `76d9aa1b39b19ce2681784d9b0fc3ef974448d8e`, branch
`feat/acp-devin-arbitration-antigravity-subagents-and-session-durability`.

## Decisions

- **Requests of an ended process.** The factory keeps what a session was asking when its process ended. A resumed
  session shows each unanswered request again under its old key, as a request of the session. The agent has to ask
  again before an answer can reach it, and gets the kept answer only when method, id and everything shown are the
  same. Another command under the same call id is a new request. A turn the person stopped keeps nothing.
  An approval counts only in the access and plan mode it was given in, otherwise the person is asked again. A kept
  answer stays with its request until the agent has it.
- **What goes to disk.** `caches/acp-requests` holds keys, sequence numbers and SHA-256 digests, with no text and no
  answers. After a host restart a repeated request therefore keeps its key, but it is only shown once the agent asks.
- **A repeated open request** is one prompt. Every copy gets the answer.
- **Interjections.** The id of a queued steer comes from its first input id. Withdrawing sends `$/cancel_request` for
  that steer's own prompt, and only the agent's answer that it was cancelled counts as withdrawn. An agent that does
  not answer within two seconds leaves the message as sent.
- **Desktop.** The host tells registry agents whether its own desktop helper is active. `warn` is the default,
  `deny` and `off` are the other values of `computerUseArbitration`. A call for which the agent asks no permission
  cannot be held back. A subagent that asks between turns goes to the person even in full access, because no notice
  can reach the thread then.
- **Subagents.** A stop cancels the child's own session. A run whose single subagent has a readable session waits for
  it as a batch does. `run_workflow` is a row of child work. Version 2 child frames are read for every registry agent
  except Claude Code, whose Agent call already has the row.
- **Reasoning in history** is cut where handoffs and checkpoints read replies and plans. The person's own text and code
  fences stay.

## Not reachable yet

- Withdrawing an interjection has an engine method and no host command or control in the apps.
- The two new registry settings are accepted by the provider configuration command and have no field in Settings.
