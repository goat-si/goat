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

- Cards have their own rule for payment gateways. A card stays bound to the page it was saved for. The fill finds the
  frames of 13 listed gateways itself (page-scripts/card_gateways.json, https on the usual port only). It asks each frame a
  person can see on the page, without any value, which parts it shows a field for, and sends it only those parts.
- Every document around the frame must have the card's own https origin, and the page itself must have put the gateway into
  the frame. Otherwise the frame is left out, and top_origin_mismatch is the answer when nothing was filled. A gateway the
  person blocked stays closed.
- All parts go to one gateway, first to the frame with the number. When it is not clear that exactly one visible form takes
  this card, nothing is typed, the ref stays usable and the answer is card_form_unclear. That covers a second number field
  (also one of the page's own), fields without one for the number, a frame that is loading or does not answer within three
  seconds, and a page without a visible number field whose gateway frames are hidden or named for a gift, loyalty or
  voucher card.
- Five of the listed hosts were visible to agents. They are now on the shared list of hidden frames, so observations leave
  them out on both engines.
- Desktop follows the same rules with the same page scripts (card_frame.js, fill_frame_proof.js, fill_fields.js). It finds
  the iframes in a page snapshot, opens a debugger session to each one for the length of the fill, and closes it after.
- Right before the card is typed, Desktop checks that no agent script or route touched the gateway's origin, and fences
  that origin together with the page. The direct engine did this already.
- A stop, the deadline or the loss of the tab while Desktop reads the frames ends the fill before anything is typed.

## Limits

- Copies inside the CDP message, the WebSocket buffer and the relay request are not cleared. Neither are short-lived
  copies of the redactor's forms while it is built.
- direct_cdp/witness.rs keeps only hashes, counters and flags, so nothing there needed clearing.
- Desktop reads the public suffix list through a yes or no check, so it puts city.kobe.jp and kobe.jp into one site. Rust
  keeps such exception names apart. No two exceptions in the list share a parent, so no two customers are merged.
- Desktop has no site for https subdomains of localhost and refuses their frames. Rust fills them.
- A gift card field in a gateway frame is recognized by the page's names around it and the frame's address. One that
  neither of them names looks like a payment card field.
- A panel collapsed inside a closed shadow root counts as open, because the browser does not tell scripts about it.
- The look at what a person can see ignores clip-path, and it takes a frame below the fold for hidden when body, instead of
  the document, is the scroll box. A number field of the page inside a same-origin frame is not counted as a second form.
- After a card fill the focus stays in the gateway's field, so a key without a target goes there. Fields of the page itself
  behave the same way today.
- Desktop does not look for a gateway inside a frame of another site. Nothing is typed there, and the answer is that no field
  was filled. The direct engine answers top_origin_mismatch for it.
- Follow-up: the regional hosts of listed gateways and checkout.shopifycs.com are not on the list. Add one only after it was
  seen on a live checkout.
- Desktop checks the documents around a field only when the caller names its frame. Observed references always do.

## Checks

- a_frame_that_goes_away_as_it_is_filled_leaves_the_page_fenced fails with the old "Cannot find context" rule and passes
  now. It runs in real Chrome over https pages.
- Independent reviews of the sign-in rule found no P0 or P1. The first review of the gateway frames found five hosts that
  were not hidden, and the second a gift card field inside a gateway frame. Both are fixed and tested.
- a_gateway_frame_gets_only_the_parts_it_shows_and_only_on_the_cards_own_page runs in real Chrome over https pages. It fails
  when one of these checks is taken out: hidden fields, hidden frames, gift cards, a second number field, self-moved frames.
- On Desktop, DesktopFormsChromium.test.ts does the same in real Chrome with the listed hosts. Each of 18 checks was taken out
  in turn, and the test failed every time.
- A probe filled the same frames through webContents.debugger in Electron 45.7.0, also after an observation had closed their
  sessions, and beside an unrelated frame that did not answer.
- The review of the Desktop part found that a card was still typed after a stop or the deadline while frames were read. The
  fill now asks again right before each frame is typed into. What was typed before a stop is told as a partial fill. A page
  that stops answering while its frames are looked for gets nothing.
- NOT RUN: a card fill in the packaged Desktop app and on a real checkout.
- NOT RUN: the whole workspace Rust build and tests, because the machine lacks the OpenSSL headers.
- The pull request lists every command and result.
