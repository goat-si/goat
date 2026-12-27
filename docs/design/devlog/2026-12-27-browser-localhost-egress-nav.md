# A public page around a localhost page asks as the localhost page

## Goal

While a tab shows a localhost page, no request of the page after it or before it passes as the localhost page's. The first open gap
of [2026-12-27-ci-full-four-rust-failures.md](2026-12-27-ci-full-four-rust-failures.md) (#7542). Localhost pages keep their own requests.

## Baseline & Audit Evidence

Base `2d0452f744`. Observed with Chrome 157 on Linux x64:

- The guard judged a request by the address its frame last reported, and the proxy's grant for a WebSocket by the address of the tab.
  The next page's requests can come before its commit is reported, and the last ones of the page before can come after it.
- **It could be used.** Public page, localhost page, Back: the public page opened WebSockets to a localhost port the agent never opened,
  8 or 9 times in 12 returns, in 5 of 5 runs of the product's own browser stack.
- In a separate trace, the restored page's fetch was paused before the commit in 18 of 30 returns. In 20 plain navigations it never was.
- When a public page is left with Back, what it sends from `pagehide` and with `fetchLater` is paused **after** the localhost page's
  commit, without a Network id. The first version of this fix let that through, and the grant it left let WebSockets through too.
- A page restored by Back, or answered by its service worker, pauses no document request. `Page.frameStartedNavigating` came before
  the new page's first request in every kind of navigation traced.
- `Network.requestWillBeSent` names the document of a page's ordinary requests. Some requests are reported under **their own** address:
  a preflight and a worker's script (empty loader), a prefetch and `fetchLater` (the request's own id as the loader).
  A preflight's report names the request it is for. The two come in no fixed order.

## Decisions

| Layer | Where | What |
|---|---|---|
| Signal | `events.rs` | `Page.frameStartedNavigating` marks the frame as being left. A move within the document does not |
| Signal | `events.rs` | A paused document request marks it too, for a Chrome that does not announce navigations |
| Signal | `events.rs` | The commit ends the mark. A page restored by Back has another loader, and ends the oldest history navigation |
| Signal | `events.rs` | `Network.loadingFailed` of any session ends a navigation without a document (a download, no content, `mailto:`) |
| State | `network_record.rs` | Navigations under way, up to 1,024 frames and 8 each. One over the cap counts for every frame until the tab closes |
| State | `network_record.rs` | Each reported request keeps whether a localhost document made it (a flag, no address), a preflight its cause |
| Rule | `fetch_fence.rs` | `shown_document_asks`: one rule for both levels of the guard |
| Wait | `fetch_fence.rs` | A request not reported yet uses the wait of #7542, with its 2 s and 128 requests |
| Socket | `events.rs` | No proxy grant for a socket while the tab leaves its page |

- The rule for a request to this computer from a frame that shows a localhost page, in order:
  1. The report decides: it names the document shown, or tells whether a localhost page made the request.
  2. The Referer decides. A page cannot set another origin's.
  3. In a tab whose session reports requests, one without either waits for its report, and is refused if none comes or it does not tell.
     So is a request without a Network id, in any tab, unless it loads a document.
  4. What is left (attached Chrome tabs, frames in another process, documents) passes only if no other navigation of the frame is under
     way. For a frame's document the parent counts too.
- The rule only takes rights away. If it fails, the guard gets no initiator, so requests to public addresses and to origins the agent
  opened are judged as before.
- #7542 dropped the Referer because it was used to **grant** a page an address its frame did not show. Here the frame already shows
  a localhost page, and the Referer only confirms it.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/browser-localhost-egress-nav-transition` | SECURITY-LOCALHOST-EGRESS-NAV | this entry | on `2d0452f744`, `goat2` merged at `de19dfc1d1` |

## Review

Independent review by `gpt-6.1-terra` (xhigh), read-only.

- Round 1, on `e06113747f`: two P1 and one P2, all fixed. A navigation over the cap was forgotten once others ended. A request no report
  names passed if the frame's document had not changed, which led to the `pagehide` case above. A failed navigation of a child session
  was not noticed.
- Round 2, on `22b7772c83`: the three fixes hold and no new P0 or P1. One P1 that was there before (the first open gap) and one P3 in this
  entry, corrected. After round 2 only tests and this entry changed: `paused` in `ops_routes_tests.rs` now carries a Network id, and one
  test there a Referer, as Chromium sends them.

## Verification Proofs

Linux x64, Chrome 157, on the final code:

| Check | Result |
|---|---|
| `cargo test -p goat2-host-screen --lib --locked` | 1270 passed, 0 failed, 1 ignored (needs a signed-in Aside) |
| The final `security_fetch` tests with the guard of the base | 3 of 11 fail, the three tests of this gap |
| The same with the fix | 11 of 11 pass, and in 100 of 100 repeated runs |
| `pdf_prints_plain_pages_and_refuses_pages_with_secrets` (#7542) | 400 of 400 runs pass |
| 20 single changes that each break one part of the rule | each fails a test |
| `cargo clippy -p goat2-host-screen --all-targets --locked -- -D warnings`, fmt, discipline, ratchets | pass, no ceiling raised |

- The repeated runs were one copy at a time beside two busy loops on 4 cores. #7542 ran 16 copies at a time, which this machine cannot
  carry, so they are weaker evidence for the timing. The failing order itself is covered by #7542's test, which sends it.
- Three of the 20 changes went unnoticed at first. Two led to better tests, and the third had not broken the part it was meant to.
- After merging `goat2` at `de19dfc1d1` (#7540 changed the same function in `events.rs`), merge commit `b77cc790cb`: 1345 passed,
  0 failed, 1 ignored. Clippy, fmt, discipline and ratchets pass. The repeated runs and the 20 changes were not run again.

## Open Gaps

- **P1, did not start here:** the proxy's grants belong to the whole context and stay. A public page can open a WebSocket to an origin the
  agent opened, and to any localhost endpoint a localhost page was allowed to use before. Needs its own change: a grant per connection.
- An attached Chrome tab reports no requests until its record is on. There, a preflight that a public page with a no-referrer policy
  sends as it goes can pass as the localhost page's. The request itself has no Network id and is refused.
- Stricter for localhost pages than before: what is sent without a Network id (from `pagehide`, with `fetchLater`, by a worker) needs a
  Referer, and new WebSockets are refused while the tab is being left.
- When a page asks "leave this page?" and the answer is no, Chrome reports no end for a navigation that the browser started (an address,
  reload, Back). The tab then counts as being left until its next page, and a localhost page is refused new WebSockets that long.
  Observed with Chrome 157. It only refuses too much. A fix has to end that one navigation without ending another one under way.
- A worker's fetch does not arrive in a headless tab even for a localhost page's own origin. The base does the same.
- NOT RUN: macOS, Windows, an attached Chrome tab with the real extension.
