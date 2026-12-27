# iPhone: the first list request of a connection

Base: goat2 `71509cb478`. Since #7376 the first `subscribe_cards` of a connection waits for the hello of the host.

## Cause

The change to connected is handled on the drain queue, the hello on the thread its frame arrives on. Between the takeover of the socket and
the moment the request is held, a hello found nothing held and sent a raw frame of its own, without a retry.

| Order | On `71509cb478` |
|---|---|
| Hello before the request is held | One raw request with an ID of its own. Tests that answer with a fixed ID wait forever. |
| The held request is dropped while that raw send runs, then the send fails | No request until the next connection |
| Hello after the takeover, before the phone looks for one | Two requests on one socket |
| Raw send fails before the request is held | The held request goes out. No fault. |

`c2a52f4988` has the tests with a forced pause. The first three fail on the unchanged code for these reasons, the fourth passes.

## Decision

- `HeldFirstCards` has the state of each socket: held, sending, sent. Whoever takes the held request sends it, always with retries.
- A hello asks for more only when the request was sent. During the send it does nothing, and the sender looks for a hello afterwards.
- `claimFirstPage` chooses the page and says whether the host sends only active cards, both from the same hello. Neither lock is held during a
  call to the bridge or the governor.
- A second request, which a late hello asks for, replaces the first once its send returned or its answer is here. Until then the first one counts.
  Before, a failed send left the first answer to end the new one, which removed threads from the list and the saved list, or the phone ended
  the only request it had. An answer is complete only with the end of its own request.
- A list of retained subscriptions without `subscribe_cards` is no reconnect. A thread opened during the first connection caused that, and
  projects, inbox and settings were not asked for either.

## Tests that looked too early

After a hello another thread can send the first requests. With a pause of 300 ms before the request is held, 3 tests in 139 classes that say hello
failed: they read the topics right after the hello. They now wait for `waitForDrainIdle`, and pass with a pause of 1 s.

## Known

- When an upgrade fails to send, it is not tried again. The list of the request before it stays.
- After four failed sends on one socket the first request is not tried again until the next connection.
- The retry of a first request that was replaced meanwhile still goes out. Its answer is ignored.
- Swift frames of a socket that is neither open nor being dialed are dropped before the hello is read (`isCurrentSocket`), so a late hello on
  a replaced socket does nothing.
