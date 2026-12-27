# lane=full: four Rust failures, one of them a browser bug

## Goal

CI `lane=full` run 52029083068 on `2254122407` failed in four Rust tests. Base of this work: `fc2c33d7b6`.

## Causes

| Test | Cause | Fault of |
|---|---|---|
| parity `every_provider_produces_the_scenario_trace` (6 of 28 cells, all Cursor) | #7500 starts Cursor with `--trust` under Full Access. The fake ACP agent refused the new argument | the fake |
| screen `pdf_prints_plain_pages_and_refuses_pages_with_secrets` | The headless browser blocked the page's stylesheet, see below | **the product** |
| bot `two_desktops_join_the_pool_by_default_and_lose_no_conversation` | The host writes a run's answer after the line that ends the run. The test went on when the run had ended, so its next line could land before the answer | the test |
| host `a_result_for_a_parent_out_of_use_is_posted_once` | The injected write fault holds for every thread. It could hit the child before its `run.accepted` line. The child then ended with an unknown outcome, which wakes the parent and is not posted to the board, as designed | the test |

### The browser bug

The egress guard judges a page's request to this computer by the address of the frame that made it. That address comes with
`Page.frameNavigated`, and the request with `Fetch.requestPaused`. Chromium sends the two from different processes, in no fixed order.
When the request came first, the frame still had the address before it (`about:blank` in a new tab), and the guard refused it. A page on
localhost could so lose a stylesheet, script or picture at random, more often on a busy machine.

A trace of 400 runs showed it: the guard refused the stylesheet in the 3 runs that failed and in none of the 397 others. The test
failed because the text it looks for comes from that stylesheet. The PDFs that were printed did not hold that text, so no secret got out.
The default of `browserCaptureRedaction` (#7495) has no part in it: the test sets the mode itself, and PDFs follow the setting as decided there.

## Decisions

- A refused request to this computer waits up to 2 s until `Network.requestWillBeSent` names the document that made it. If the frame
  shows that very document, the request is judged again by the same rule. If not, or if no document is named in time, it stays refused.
- That event comes from the same process as the commit and always after it: 800 of 800 traced runs, 11 of them in the order that failed.
  GOAT already turns on `Network` for every headless tab, and both levels of the guard get the id that links the two events.
- The document is compared and the request judged under one lock. The guard also tells the proxy which addresses it let through, so a page
  that changed in between could otherwise leave a permission behind for a request that is refused in the end (review, P1).
- At most 128 requests of a tab wait at once, and each is woken only by its own name. Past that a request is refused at once.
- A redirected request never waits. The guard judges it by the hop before it too, and that hop may be forgotten by then.
- The first versions guessed the document from the Referer. Three rounds of independent review found ways around the guess (a forgotten hop,
  a blank page with a local page's origin, two commits in a row), so the document's identity replaced it. The test covers each of them.
- The two test faults are fixed in the tests, which now wait for the stored line they depend on.

## Verification Proofs

Linux x64. The same binary arguments and number of copies at a time before and after:

| Test | Copies at a time | Before | After |
|---|---|---|---|
| parity matrix | 1 | 6 of 28 cells failed | 28 of 28 passed |
| screen PDF | 16 | 3 of 400 failed | 0 of 1000 failed |
| bot | 32 | 38 of 200 failed | 0 of 400 failed |
| host | 32 | 17 and 25 of 200 failed | 0 of 400 failed |

`a_request_that_beats_its_pages_commit_is_judged_by_the_document_that_made_it` sends the events in the failing order, at both levels of the
guard, with the requests that must stay refused. It fails without the wait and without the check of the document.

## Open Gaps

- The opposite order is not handled, and did not start here: when a tab leaves a localhost page for a public one, a request of the public page
  that comes before its commit is judged as the localhost page's. Found by reading the code, not reproduced. The named document can close
  this too, but then every request of a localhost page has to wait for its name, which needs its own change and measurement.
- The guard remembers 2,048 hops. A redirect whose hop before it is forgotten is judged by its page alone. This did not start here.
- A redirected request, and one of a frame in another process, can still be refused when it comes before its commit.
- NOT RUN: macOS and Windows.
