# Child frames in the offline sandboxes cannot use WebRTC

Base `96b9f6ce2ad38ca59e2afc1b2e7bbce349c70d84`. Follow-up to P2-05 (`2026-12-25-p2-05-security-backpressure-hardening.md`), which recorded that Chromium ignores `webrtc 'block'`.

## Goal

Author script in a live visual, an html.render page or a saved artifact cannot get a child frame with a working `RTCPeerConnection`.
The pages themselves keep rendering. This closes child frames. It does not close every way such a page can send data (see Open gaps).

## Baseline & audit evidence

Observed in Chromium 160.0.8195.19 with a loopback UDP listener as the STUN server:

- The lockdown removes the WebRTC constructors from the page's own window only. A child frame has a new window with all of them.
- Every shell already has `frame-src 'none'` and `object-src 'none'`. They stop `blob:`, `data:`, object and embed children. Chromium does not apply `frame-src` to
  `srcdoc` or `javascript:` children. `child-src` would add nothing: it is only the fallback for `frame-src` and `worker-src`, and both are set.
  So this change has no CSP edit.
- An `about:blank` child is cross-origin in the sandbox, so the page cannot read its window.
- Recursive hardening of the child is impossible for the same reason. The frame has to go before its document commits.

| Delivery path | Script text | Where it is put in |
|---|---|---|
| Live visual | `SANDBOX_EGRESS_LOCKDOWN_SNIPPET` | `liveVisualShellDocument.ts`, generated `public/live-visual-shell.html` |
| html.render | `egress_lockdown_bootstrap()` | `html_render/scan.rs` `inject_bootstrap` |
| Saved artifact, host route | `egress_lockdown_bootstrap()` | `artifact_render/mod.rs` `serve` |
| Saved artifact, hosted web | both | `ArtifactFrame.tsx` `attachHostedDocument` |

## Decisions

1. **A frame guard runs right after the lockdown** (`SANDBOX_FRAME_GUARD_LINES`, `packages/goat2-client/src/sandboxLockdown.ts`). A `MutationObserver` removes `iframe`, `frame` and `fencedframe` in a microtask. A child
   document commits in a later task. It checks added nodes only.
2. **Every scripted shadow root is observed.** `attachShadow` queues the microtask that observes the root before it attaches it, so an error or a full stack in
   between cannot leave a root unobserved. Roots are never clonable.
3. **The parser creates no declarative shadow root**, because a closed one cannot be observed. `shadowrootmode` is renamed to `shadowrootmodx` in the page text,
   in `document.write` and in every HTML method that can parse one (`setHTML`, `parseHTML`, `appendHTML` and the like, with and without `Unsafe`). The guard attaches
   the renamed roots itself.
   `document.write` can build one tag from several writes, also nested ones. So every written `<template` also gets an invalid `shadowrootmode` as its first
   attribute. The HTML parser keeps the first of two attributes with the same name, so nothing written later counts. A write that ends inside
   `<template` keeps those characters (9 at most) for the next write.
4. **One text.** `crates/goat2-host-assets/src/assets/sandbox_lockdown.js` is a generated copy of the TypeScript snippet. A test compares them byte for byte.
5. **A hosted page always ends outside a tag.** The hosted shell writes the page with the parser's own `document.write`, which stays open when the page replaces
   `document.close` or writes from a custom element. `injectSandboxEgressLockdown` adds `<!--'">-->` at the end: a comment in normal content, and the end of any
   unfinished tag or quote.
6. **The script text is not first-frame code.** The guard adds 1,369 B gzip, and `goat2` was 252 B under one first-frame budget. The text now has an entry point of its
   own (`@goat2/client/sandbox-lockdown`), and the shell document builder is in `liveVisualShellDocument.ts`, loaded by the dialogs and "Save as artifact". The first
   frame is 1,070 B smaller than `goat2` alone. The inline visual always loads the shell by URL now. Its `srcdoc` fallback was for `file:` and `about:` pages, which
   neither the web nor the desktop app has, and the page's own CSP blocks the script in it. The dialogs keep theirs: they load on demand, so it costs nothing.
7. **Rejected:** Trusted Types (does not cover parsed markup, breaks pages without a default policy), nonces (inline handlers in a child still run).

What authors can notice: a `srcdoc` iframe disappears without a placeholder. A script that runs while the page is parsed sees `shadowRoot === null` for declarative roots,
which attach when parsing ends. `stream*HTML` methods throw. Written templates show `shadowrootmode=x` in `outerHTML` and in script strings.
A write that ends in `<` loses it when it is the last one or is nested in another write. `clonable` is ignored, and a declarative root loses
`shadowrootclonable` and its slot assignment. A visible code sample that spells the attribute shows `shadowrootmodx`, and a local image path that contains
the word is not found. A browser without `attachShadow` or `MutationObserver` gets no guard.

## Audit and review

- Plan audit round 1 (Opus 5.6, high): 3 P0, 2 P1, 5 P2, 4 P3. The P0s broke the prototype: `CharacterData` HTML methods, `Object.prototype` pollution, and stack exhaustion
  between attach and observe. The P1s were vectors the static rename hid from the runtime hooks, and no test of the host route.
- Plan audit round 2: 1 P0. The safe HTML methods keep a declarative root, and a frame can be added to it later. Fixed as proposed, with four new vectors and a test that
  fails on any HTML method the guard does not know.
- Code review of the first commit (Opus 5.6, high): FAIL, 1 P0, 2 P2, 4 P3. The P0 was a nested `document.write` that opened the template tag after the outer write
  was checked. The first-attribute rule replaces the state the guard kept until then. The P2s (test servers left open, a comment inserted into split writes) and
  the P3s are fixed, except the image path, which is listed above.
- Code review round 2: 1 P0 and 3 P3. The nested write was closed. A hosted artifact that ends inside `<template` could still be finished by a later write (decision 5).
  One P3 is fixed (held text no longer reaches a nested write), two are listed above.
- Code review round 3, on that fix and the split of decision 6: PASS, 0 P0 and 0 P1. 45 page endings with both triggers gave 0 packets, and 63 rows
  leaked in the control without the page end. Of 4 P3, the web comments and this file are fixed, the dialogs' fallback stays (decision 6), and the comment in the
  Android copy waits for its own change (open gap 2).
- No separate architect consultation was run. The lane named two reviews, the plan audit and the code review.

## Verification proofs

`apps/web/src/artifacts/sandboxChildFrame.browser.test.ts` gives every vector its own UDP listener. A vector must report that its script ran to the end, and a positive
control must receive packets.

| Surface | Vectors | Packets per vector before | After |
|---|---|---|---|
| Hosted artifact, host artifact, html.render | 50 each | 4 or 8 | 0 |
| Live visual | 28 | 4 or 8 | 0 |

"Before" used the production files of the base commit with the final test files: 11 of 29 tests fail (7 packet tests, 4 method tests) and no vector is silent. After: 29 of 29 pass.
On the first commit of this branch the five nested `document.write` vectors sent packets, so they catch the bug the review found.
On the second commit all ten vectors for a page that ends inside a tag did, on the hosted surface only.
The host pages in this test are put together from the same files Rust includes. Rust tests pin where `prepare()` and `serve()` put them.

One-off check with pages written by the real `prepare()` and served with `HTML_CSP` in two parts: 0 packets for a parsed frame, a closed declarative root in a
fragment and in a full document, and a root split between a write and the page. The same markup without `prepare()` sent 3 or 4. This ran before the
first-attribute rule. A page that pauses inside a `<template` tag while a timer calls `document.write` also sent 0, checked after it.

Linux x86_64, all passed: `goat2-host-assets` tests (381) and Clippy with `-D warnings`; `goat2-host` tests `html_render`, `artifacts_render`, `assets`,
`remote_thread_view`; `pnpm -r typecheck`; `check:entry-bundle` (`live-voice-session` 20,930 of 21,000 B); `check:ratchets`; `check:parity`; `check:regex-linear`.

NOT RUN: Safari and Firefox (only Chromium was measured), Electron, native iOS and Android, a child frame that Chromium places in its own process
(`--site-per-process` with sandboxed-frame isolation gave 0, but the child stayed in its parent's process), `lane=full` and the opt-in CI jobs.

## Open gaps

1. **Self-navigation (hosted web).** The frame can navigate itself to a `blob:` document with a new window (measured, 3 to 4 packets). The app's `frame-src` also allows `https:`, so
   a navigation can carry data in its URL without WebRTC. The fix is an outer frame whose own CSP governs the navigation. By its code, the desktop refuses it
   (`isAllowedSubframeNavigation`). Needs its own lane.
2. **Native apps.** The iOS and Android copies and `goat2-client-rich` have the old lockdown. They need evidence from a device.
3. **MCP app frames** (`McpAppFrame.tsx`) run scripts in a sandbox without this lockdown, and raw `text/html` asset routes and the dev-only demo route have only the CSP.
4. A future browser API that creates a shadow root or a frame in a new way. The method test catches new HTML methods in the Chromium the tests run.
