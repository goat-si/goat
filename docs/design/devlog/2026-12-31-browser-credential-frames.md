# Credential fills in frames, and secrets left in memory

Base: c848569e7cc9d16137daf725c993d64546892985.

## Problem

- A page made to deceive can put a real sign-in frame of another site inside itself. The fill checked only the frame's own
  origin, so a saved login could be typed there.
- crates/goat2-host-screen/src/direct_cdp/ops_fill.rs read the browser's "Cannot find context" as proof that nothing was
  typed. A page that takes its frame away on the input gives the same answer after the secret arrived. The fence was lifted
  and the one-use ref went back.
- Copies of filled and observed secrets were freed without being cleared.

## Decisions

- A frame takes a login, secret or one-time code only when it and every document around it are https and share one
  registrable domain. Names under a private suffix, such as two customers of github.io, are different sites. A chain of
  documents that all have the secret's own origin stays allowed as before, also over http.
- The browser lists the origins around the frame (ancestorOrigins) in an isolated world. The host judges the list before
  any secret is sent, and the call that types compares it again. Anything else answers top_origin_mismatch, and the ref
  stays usable.
- This ends fills into embedded sign-ins of another site. The person completes those, or the agent opens the sign-in
  site in the tab itself.
- A lost context after the call started counts as an unknown outcome. The tab stays fenced until it closes.
- The fill arguments, the fill memory, the secrets seen on a tab and the redactor's forms are cleared when dropped.

- Cards follow the same frame rule for now, so a card field in a frame of another site is refused too. Payment gateway
  frames get their own rule in the next change.

## Limits

- Copies inside the CDP message, the WebSocket buffer and the relay request are not cleared. Neither are short-lived
  copies of the redactor's forms while it is built.
- direct_cdp/witness.rs keeps only hashes, counters and flags, so nothing there needed clearing.
- Desktop reads the public suffix list through a yes or no check, so it puts city.kobe.jp and kobe.jp into one site. Rust
  keeps such exception names apart. No two exceptions in the list share a parent, so no two customers are merged.
- Desktop has no site for https subdomains of localhost and refuses their frames. Rust fills them.
- Lists of known secret values that the wait and frame log checks build for one call are not cleared yet, nor are values
  under four characters that the print check leaves out.
- Desktop checks the documents around a field only when the caller names its frame. Observed references always do.

## Checks

- a_frame_that_goes_away_as_it_is_filled_leaves_the_page_fenced fails with the old "Cannot find context" rule and passes
  now. It runs in real Chrome over https pages.
- Two independent reviews of the change found no P0 or P1. Their smaller findings are fixed or listed above.
- NOT RUN: the whole workspace Rust build and tests, because the machine lacks the OpenSSL headers.
- The pull request lists every command and result.
