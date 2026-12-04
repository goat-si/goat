# 003 — Forge threat model and must-pass controls

The assets are forge accounts and tokens, repository contents and write access, PR merge/close
authority, local git credentials/configuration, thread identity, and the integrity of helper build
artifacts. A compromise can push or merge code under the user's account, read private PR content,
or expose a credential to the model or logs.

## Entrypoints and attackers

- UI WebSocket commands/subscriptions and source-control settings input.
- Agent MCP calls, prompt-influenced URLs/repository names, review text and requested actions.
- Helper JSONL frames, provider/API responses, CLI output and process failures.
- Local git remotes/config/hooks and concurrent worktrees.
- v1/npm dependencies and the packaged helper artifact.

The relevant attacker is hostile retrieved/provider text, a malicious or compromised repository,
prompt injection that induces an agent tool call, an untrusted local process trying to impersonate
the helper, or a poisoned dependency. A second local account on the same machine is not expected to
read owner-only files, but file modes and destination binding still limit that blast radius. Remote
provider responses are data, never instructions or authorization.

## Trust boundaries and controls

| Boundary | Control and must-pass observation |
|---|---|
| UI/MCP → Rust host | Strict closed input schemas; server-issued caller/thread identity; repository ownership checks; explicit read lease or visible surface; per-call deadlines. Agent-thread writes pass the active-run fence and writable/non-plan policy. Every outside PR write is refused with the owner-approved Part 10 reason before reservation/log/provider effects. Unknown fields and cross-thread/resource access fail before helper dispatch. |
| Host → credential store/reader | Separate P3-V `FileSecretStore` directory for forge envelopes; `SecretValue` redacted debug; request-time `ReferenceReader`; no stage-1 one-use ref reuse. Rotation/disconnect changes the generation and invalidates old reads. |
| Host/helper → forge destination | Canonical provider, normalized host/port and repository must match the admitted request and stored destination. Wrong host, redirect to another origin and host mismatch are refused before credential injection. GitLab tokens enter only the validated `glab` child environment. |
| GitLab activation probe | The actual glab api redirect matrix proves the initial controlled endpoint receives its synthetic credential and the cross-origin endpoint receives no request. A credential-free redirect still fails. The CLI/binary-specific proof precedes credentialed activation; an inconclusive result disables it. |
| Rust ↔ Node helper | Versioned JSONL, bounded byte-based frames/results, validated response shape and request id, process-group isolation, no inherited forge token, fixed public errors, dropped/sanitized stderr. Timeout/crash of a write is unknown and is reconciled by a read, never replayed automatically. |
| Agent/panel → merge/close/action | Dock decision binds exact thread, canonical PR, operation, arguments and reviewed head where applicable. Missing, declined, stale, mismatched, replayed and already-consumed decisions all produce zero provider calls. Atomic consume precedes dispatch. |

Outside MCP clients are deferred by the owner to Part 10. Every outside PR write, including
merge/close/action and guide generation, answers fixed `capability_denied` with the Part 10 reason
before reservation, dock/log or provider effects. No session issuer or external action route is built.
| Git operation → local checkout | Explicit cwd and validated refs/remotes; credentials never in argv, URL or persisted config; preserve shared-config locking; no automatic retries after ambiguous push/write results. |
| v1 source/npm → packaged helper | Pin v1 sources, use existing locked/v1 dependency versions, review lockfile and install scripts, fail unresolved aliases, run clean-directory artifact smoke and repository-native static/secret scans. |

## Assumptions and limits

- The host and helper run as the same OS user on the repository's machine. The helper is not a
  security sandbox from a malicious process already running as that user; process isolation limits
  crashes and accidental disclosure, not a fully compromised host.
- P3-V owns secret storage primitives and reviews the forge adapter. P3-G does not implement the
  generic stage-4 HTTP token-substitution product.
- Explicit MCP reads receive a one-shot lease and may perform that requested read without a visible
  tab. They never create polling. Explicit watches, policy-enabled automatic watches on
  created/agent links and authorized push/turn-completion refresh may run headlessly. Automatic
  watches do not hold Working like explicit watches; ordinary hidden surfaces make zero calls.
- A turn terminal event is the v1-compatible trusted refresh signal for agent-driven git pushes
  (`ThreadPullRequestService.ts:492-509`). Toolbar push uses its direct confirmed result. This does
  not claim to detect and refresh mid-turn after every arbitrary shell command.
- Live credential and Dev-app verification requires the owner/lane-G credentialed machine. Local
  canaries, wrong-host cases and mock providers are mandatory here; live absence remains NOT RUN.

No unknown assumption remains that changes the selected design. If P3-V cannot supply the agreed
store/reader behavior, real credentials stay disabled and wp2 stops for that interface rather than
adding a fallback to environment/global tokens.

Guide workers use normal admission and a driver-enforced read-only/never-approve execution policy.
The engine API advertises that capability; Codex is eligible only after its real read-only sandbox
and never-approve transport mapping passes tests, and every other driver refuses until it proves
equivalent enforcement. Host request rejection is a backstop. Untrusted PR content
cannot open an approval/question: any engine request is declined and the run fails. Guide workers are
filtered from ordinary thread/agent surfaces by `ThreadKind::ReviewGuide`, while the PR exposes View
log/Cancel and usage. Their product scratch is `<dataDir>/scratch/forge/guide`, cleaned and swept as
owner-approved. A missing P5-P verified project/repository identity fails with visible guidance.

Guide workers additionally receive no GOAT MCP endpoint or bearer token. The engine transport omits
that configuration, host grant issuance refuses ReviewGuide, and a deny-all grant policy rejects
direct goat_call/thread.start/request.ask and every other host effect if a token is presented. Tests
cover both no-credential injection and direct-call refusal.

## Helper-held credentials (WP2 build decision, 2026-11-30)

A GitLab token read from `glab` never leaves the helper: Rust receives only provider, origin, account and an
opaque fingerprint, and the helper rereads and compares it immediately before launching `glab`. Rust's
cross-credential check therefore covers only host-held values. The helper enforces the same rule for the
values it holds: every successful result of every provider is checked against all in-flight request
credentials and every `glab` token read in this helper generation (memory only, replaced on rotation),
and a match is refused with the fixed transport error. **Accepted residual:** a result Rust cached before
the helper first read a given `glab` token is not rechecked against that token. Recorded for the WP2
independent review.

## Provider child cleanup (WP2-CR9 / WP2-CR10, 2026-11-30)

On Unix each provider request runs in a separate group. A fixed, credential-free shell starts an
in-group watcher that acknowledges readiness on a control fd and watches a lifeline whose only
write end belongs to the helper. The launch wrapper receives complete launch data on a separate
fd after readiness; partial data or EOF before handoff cannot launch the CLI. The helper closes the
lifeline on child exit, cancellation or timeout; helper death also closes it. EOF or read error makes
the watcher kill its own current group, without an externally recorded group ID. The helper drains
pipes and waits boundedly for live members to stop before settling; cancellation does not kill other
requests. Rust signals the helper group while its leader remains unreaped, then reaps it. All host
processes, including the GitLab probe, share one process port.

**Accepted residuals:** a descendant that calls setsid/setpgid can escape; something other than the
helper killing the watcher leaves the group without its lifeline; after complete handoff the CLI may
start before the watcher observes helper death (eventual cleanup, not zero provider effect). Windows
cleanup remains direct-child-only until a job object is added (already recorded for WP1 in
`docs/PROVENANCE.md`).
