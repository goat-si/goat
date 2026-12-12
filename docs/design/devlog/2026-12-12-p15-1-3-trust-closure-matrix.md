# P15-1 + P15-3: trust closure matrix, CDP mask and cookie guard, Claude auto-memory rollback

## Goal
Part 15 Wave A on lidge. Three outcomes:

1. Every RC-DOC / RC-IMG document and media trust case is proven by one table-driven suite, and the
   real gaps it exposes are closed (fail closed before and after realpath).
2. Browser observations never reveal a password's length, and the static `evaluate` guard refuses every
   cookie and storage read route found by probing (best effort: static analysis of JS cannot be complete;
   the dynamic value redactor and the egress guard remain the boundary, see Open Gaps).
3. Undoing a Claude turn (`rewind_files`) also undoes that turn's writes to Claude's auto memory, so a
   stale memory never outlives the undo.

## Baseline & Audit Evidence
Baseline `origin/goat2` `9091d282f22d` (2026-12-12). The Part 15 PRD files
(`01-stage-mode-phone-and-doc-closure.md`, `02-mesh-ops-secrets-and-feature-slots.md`) are not in the
repository or on lidge, so the twelve case ids below were defined from the lane brief (inferred).

Observed by reading code at baseline:
- `crates/goat2-host-assets/src/files/policy.rs`: the lexical secret check knows the 8.3 alias `git~1` but
  no other Windows short name, so `AWS~1\credentials` reached `canonicalize` (answer differs by existence).
- `crates/goat2-host-assets/src/assets/thread_media.rs` (Windows branch of `open_thread_media_file`): every
  path starting `\\` was refused before `strip_verbatim` ran, so a thread's own blob named by its
  canonical `\\?\C:\...` spelling never served (the later `strip_verbatim` call was dead).
- `packages/browser-core/src/passwordAxMask.ts` and `crates/goat2-host-screen/src/direct_cdp/redact.rs`:
  the bullet set lacked U+2219 (the desktop observation's `MASK_GLYPH_RUN` has it) and only `{ nodes }`
  AX payloads were walked, not `Accessibility.getRootAXNode`'s `{ node }`. `redact_ax_tree_passwords` has
  no caller in host-screen (no op fetches an AX tree; its `dead_code` reason names PR E4).
- `crates/goat2-host-screen/src/screen/tabs/cookie_guard.rs` and its live TS twin
  `packages/secret-redaction/src/evaluateGuard.ts` (desktop preview `evaluate` / `waitForFunction`):
  a probe of 82 adversarial expressions found 11 bypasses (21 cases in the final table).
- `crates/goat2-engine-claude`: no auto-memory handling. Claude's `system/init` names the folder
  (`memory_paths.auto`, also in GOAT 1 fixtures at `916b5ccc1b2`); Claude's own `tool_use_result` for
  `Write` / `Edit` carries `filePath` and `originalFile`. GOAT 1 had no auto-memory rollback. No host
  code calls `ClaudeSession::rewind_files` yet (conversation rewind is an open owner decision, see the
  header of `crates/goat2-host-checkpoint/src/checkpoint/reverts.rs`).

## Decisions
- The twelve cases (`crates/goat2-host-assets/src/assets/rc_doc_img_closure_matrix_tests.rs`): RC-DOC-1
  `~/.ssh/id_ed25519`, RC-DOC-2 `~/.aws/credentials`, RC-DOC-3 `.env`, RC-DOC-4 the seven read-only data
  subtrees, RC-IMG-1 `U+202F` screenshot names, RC-IMG-2 SVG `XML_CSP`, RC-IMG-3 `If-None-Match`, RC-IMG-4
  Windows thread media spellings, RC-IMG-5 CRLF/LF/CR `.txt` line parity, RC-IMG-6 links to secrets,
  RC-IMG-7 magic bytes, RC-IMG-8 UNC / device paths.
- The seven readable GOAT data subtrees, documented in the matrix header: `skills/`, `memory/`, `docs/`,
  `plans/`, `notes/`, `threads/<own thread>/artifacts/`, and the live Antigravity brain
  `providers/antigravity/<sha256(instance)>/antigravity-acp/brain/<uuid>/` minus
  `.system_generated/{logs,subagents}` (the brief's `brain/<uuid>`).
- 8.3 aliases: a `NAME~N[.EXT]` segment is refused when its stem could abbreviate a secret directory,
  file or key prefix (Windows keeps the first six characters left after dropping dots and spaces);
  `.env` aliases follow the access purpose and the template extensions stay readable.
- Cookie guard: alias-free rules run first in both twins. In code: a `cookie` member on any value, a
  bare `eval`, `Function` as a value or member, code-running globals by constant key, `import(...)`,
  and `setTimeout` / `setInterval` given a string or call result. Everywhere: `__lookupGetter__` with a
  blocked name, and string literals that name a blocked API are read as code (two levels). Inside a
  string a bare blocked global counts only when used as a value, so selectors and prose stay allowed.
  The TS twin lives outside the lane's listed ownership; it was changed because the Rust tests require
  case-for-case mirroring and the desktop preview calls it.
- Auto memory: the journal is keyed by the turn's prompt uuid (the `user_message_id` `rewind_files`
  takes), traces root and subagent `Write` / `Edit` results, and is applied only after Claude accepts a
  non-dry-run rewind. A file is restored or deleted only when it still holds what the undone writes
  left, compared without the frontmatter `modified:` stamp; anything else is kept and counted.
- Paged reads may split a CRLF pair across pages (v1 `readFilePage` rules); the matrix proves the pages
  join back to the exact file instead of changing paging.

Review round 1 (Codex `xai/grok-4.7` xhigh, REQUEST_CHANGES, 5 P1):
- Cookie guard: every blocked store (not only `cookie`) is refused through a member or constant key on
  any value except a plain local `const NAME = {...}` object that is never re-bound, passed or taken as a
  parameter (keeps the earlier R1 P2-1 `cfg.localStorage` case allowed); `this` and `opener` join the
  window hosts; `.navigator.credentials` and `.performance.getEntries*` are refused on any value; timers
  are refused as values or when given anything but a function literal, a `new Promise` executor
  parameter or a `function NAME` declaration; `javascript:` URLs are refused.
- Auto memory: subagent writes are tracked by tool id from their `tool_use` blocks and recorded as
  untraceable (kept) when the result frame carries no structured result naming the same file (GOAT 1
  captures show none). Each undo moves the file aside with one rename, checks the exact moved file,
  and only then drops or replaces it; a file is put back or into place with a hard link, so nothing
  lands over a file that appeared meanwhile (another thread of the project shares the folder).
  Memory changes only on `canRewind: true`; settled files leave the journal and kept ones stay for a
  retry; the byte count subtracts a replaced trace.
- Wakes (reviewed as P1, answered by design): writes without a prompt belong to the window after the
  latest prompt before them, which is where a rewind undoes them. A held wake replayed into a new turn
  is now attributed before that turn's prompt (as Claude's checkpoint at that message). A wake before
  any prompt precedes every rewind point and is never undone.
- P2: 8.3 aliases with a truncated secret extension (`.KDB`, `.AGE`) are refused (`.PEM` / `.KEY`
  aliases already were); protected AX nodes mask single glyphs in every field; the Windows-only test
  keeps its spelling and blob asserts when `mklink /J` fails.

Review round 2 (grok, REQUEST_CHANGES, 3 P1; all five round-1 P1s confirmed closed): a const object
that takes a window as prototype (`{ __proto__: this }`, `box.__proto__ = window`), spreads one or
holds one is no longer plain (data-only literal and no `__proto__` / `setPrototypeOf` anywhere); a
`const NAME = <function literal>` is a timer callback again (false positive of round 1); a failed restore
puts the moved file back instead of leaving the path empty; `place` copies into an exclusively created
file on volumes without hard links.

Second reviewer (Codex `anthropic/claude-opus-5-5` xhigh, per the owner's review policy while `aside`
is unavailable on lidge; REQUEST_CHANGES, 2 P1, both bypasses that also pass the base):
- The tokenizer reads more JS the way V8 does: every JS space (NBSP, BOM, U+202F, ...), line comments
  ending at U+2028/U+2029, HTML-like `<!--` and line-start `-->` comments, and regular expression
  literals in operand position. A `/` after `)` or `}` (division or regular expression depending on the
  statement) is read as division, and the expression is refused when its regular-expression reading
  would hide a quote, backtick or comment opener. Every string is judged as code (the keyword prefilter
  is gone), so text a tokenizer mistake swallows into a string is still checked.
- Destructuring a store key (shorthand, `key:`, constant computed key) from any non-data object is
  refused: parameters, `catch`, `for...of`, nested patterns.
- P2/P3 taken: a timer callback must be bound exactly once (a shadowing parameter disqualifies it);
  `PerformanceObserver` refused; `javascript:` checked after URL-parser stripping of tabs, line breaks and
  leading controls; `place` never leaves a cut copy; one turn cannot exceed the journal budget;
  `CONFIG~1` counts as `.config`.
- A remote `aside exec` Opus 5.5 review on the coordinator Mac (with the official PRDs) ran twice; its
  text could not be retrieved on lidge (this thread may not read remote history, and the wrapper's copy
  was cut at 27K tokens). Its one reported P1 was in the auto-memory rollback on the pre-round-2 head,
  matching the failed-restore data loss fixed in round 2.

Opus review round 2 on `077907136c` (REQUEST_CHANGES, 1 P1; both round-1 P1s confirmed closed in both
twins): the regular-expression lexing of round 1 dropped a regex body as one opaque token, so where V8
reads a division instead (`x++ /(c = document.cookie)/ 1`, a binding named `of` / `await` / `yield`, a
non-ASCII name, `1./…/`, a regex followed by `/`) a plain `document.cookie` passed both twins; eight
such forms were refused by the base. Fixed in both twins:
- Every regex body the tokenizer takes is also judged as code at the same string depth (two levels of
  bodies inside bodies; deeper is refused), so a misread `/` can no longer hide code.
- Lexing: `++` / `--` are one token and a `/` after one is ambiguous (a comment in between no longer
  hides the postfix); `of`, `await` and `yield` are ambiguous; `extends` starts an operand; any
  non-ASCII non-space character is part of a name (`é`, `℘`); `1.` is one number; a `/` after a
  character the tokenizer does not know (`#`, `@`, a lone backslash) is ambiguous; a regex after a
  regex is a division.
- Only a `)` that closes an `if` / `while` / `for` / `with` / `for await` head is ambiguous, so ordinary
  division after parentheses (`Math.ceil((120) / 20)`, `(a + b) / 2`) is allowed again; an ambiguous body
  holding a brace or `<!--` is refused too (template brace tracking, HTML comment).
- Regex scans share one budget per expression (four times its length plus 4096 characters) and refuse
  when it runs out: a 64K line of `/[` took about 6 s in Rust and 3.4 s in TS before, and is now refused
  in milliseconds. An operand `/` with no closing `/` on its line is read on as code (V8 rejects it unless
  it is in fact a division).
- A `{` after `)`, `=>`, `else`, `do`, `try` or `finally` opens a block, so `if (x) { cookie = 'present' }`
  is no longer taken for a destructuring pattern.

Merged `origin/goat2` `16b6fb7d64` into the branch once (no conflicts; it also changes the Claude engine
files this lane touches). Its stricter ratchets then counted three of this branch's files over 1000 lines:
the timer analysis moved to `cookie_guard/timers.rs`, the `files/policy.rs` tests to
`files/policy_tests.rs`, and the matrix is named `rc_doc_img_closure_matrix_tests.rs` (test only). The
TS regex scan takes its body as a slice, so the branch adds no `loop-string-concat` finding.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p15-1-3-trust-closure-matrix` | P15 Wave A lane (lidge) | host-assets, host-screen, browser-core, engine-claude, secret-redaction evaluate guard | base `9091d282f22d`; tip in the PR (2026-12-12) |

## Verification Proofs
Observed on lidge (Linux), working tree on base `9091d282f22d`:
- RED before each fix: cookie guard probe, 21/21 `P15_BLOCKED` cases passed the original Rust guard and the
  TS guard failed the mirrored test; AX mask tests failed with `"∙∙"` for U+2219 in TS and Rust;
  `windows_short_name_aliases_of_secrets_are_refused_before_realpath` failed on `SSH~1/config`; the matrix
  with the alias rule removed failed RC-DOC-2 with `DeletedOnDisk` for `AWS~1/credentials`; the
  end-to-end `rewind_files_undoes_the_rewound_turns_auto_memory_writes` failed with no auto-memory
  result when the `rewind_files` hook was removed. The end-to-end test also caught a bug in the first
  draft (the first init cleared the turn it arrived in), fixed with a unit test.
- GREEN: see the PR body for the final command list and counts on the PR head.
- Evaluate guard, Opus round 2 fix (scratch harness, deleted after the run): 40,000 random expressions
  built from tokenizer edge fragments got the same verdict from the Rust and TS twins (0 mismatches); of
  the 26,674 allowed, the 3,976 that parse in V8 (node `vm`, stubbed `document.cookie`, `localStorage`,
  timers) never returned or stored the cookie. A structured set (63 value-ending prefixes x 15 regex
  bodies x 10 tails, 9,450 expressions, each run as a script and inside an async function) leaked the
  cookie in V8 for 160 expressions the pushed `077907136c` guard allowed, and for 0 after the fix. The
  slowest 64K adversarial shape (regexes in character classes and strings) takes 42 ms in TS.
- `pnpm check:ratchets` on the merged tree fails only `loop-string-concat` (221 / 217) and
  `web-components-dir-files` (715 / 713). Both are over on `origin/goat2` `16b6fb7d64` itself: this branch
  changes nothing under `apps/web` and adds no `loop-string-concat` finding (counted per changed file
  against `origin/goat2`), and no commit after `b8656ced1c`, which added both ratchets, touches
  `apps/web/src/components`.

NOT RUN: the Windows-only matrix test `windows_junctions_and_verbatim_spellings_close_like_links` and the
Windows branch of `open_thread_media_file` (no Windows target on lidge; the pure spelling helper it now
uses is tested on Linux). The 52 `direct_cdp` real-browser tests in `goat2-host-screen` fail on lidge on
the unmodified base too (`Refused { reason: Unavailable }` from the tab port), so they prove nothing
here either way.

## Open Gaps
1. No host code calls `ClaudeSession::rewind_files`, so the auto-memory rollback is reachable only through
   that engine control until the host wires a Claude turn undo (owner decision on conversation rewind).
   Next step: when the host adds it, call `rewind_files(prompt_uuid, None)` and surface `goatAutoMemory`.
2. `redact_ax_tree_passwords` still has no caller in host-screen (no AX-tree op). The desktop preview masks
   with its own `maskPasswordGlyphRuns` (same glyph set now).
3. Static evaluate analysis cannot see code a page loads itself (a `<script src>` it injects); the dynamic
   value redactor and the egress guard remain the backstop there.
4. A rewind to a steer's uuid finds no journal entry (steers share their turn's entry), so it undoes no
   auto memory; a rewind to the turn's prompt covers the steer's writes.
5. Evaluate guard, known and accepted: computed keys on unclassified routes to a window or document
   (`document.body.getRootNode()[atob(...)]`, `Object.values(window).find(...)`) stay open to static
   analysis; refusals use one generic message even when a timer or code rule fired (next step: name the
   rule in the refusal); a few benign forms are refused (`setTimeout(cb)` with `cb` a parameter,
   `calc.eval(...)`, `.cookie` on a parsed JSON object, strings that quote code, and regular expressions
   whose body read as code is a refused form, such as `/eval/` or `/document.cookie/`).
6. AX: the child `StaticText` of a one-character password field still shows one bullet (length 1).
7. The PRD texts for RC-DOC-1..4 / RC-IMG-1..8 were not available on lidge; the case definitions above are
   the lane's and need a check against `part15/01` by someone with PRD access.

