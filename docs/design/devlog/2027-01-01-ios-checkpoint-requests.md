# iOS: a request kept in a checkpoint shows once

## Goal

`Build19ModelSwitchResendTests` fails on iOS when the Rust client library is linked. An approval from before the page shows twice, and
two questions come in the wrong order.

## Cause

A checkpoint line keeps the requests that are still open. Each one names its request, and the item of the engine if it belongs to one.
The projection in Swift reads both. The one in Rust read them from `request.opened` lines only.

- So Rust gave an approval item the id of the item, where the request has another id. Swift found no request under that id and made a
  second card.
- A question goes to the last message that has none. With the second card there were two such messages, so the first question went to
  the later one.
- In the output of Rust, a later answer to the request did not settle the item.

## Change

`thread_page_prepass.rs` also reads the open requests of a checkpoint of the thread itself, as Swift does. Checkpoints of a parent thread
stay out. No Swift file changes.

Android makes its cards without this part of the output and does not offer an answer on a card that knows no request.

## Verification

Base `0bcbb62fd1`, Linux x86_64.

- The extended case in `thread_page_tests.rs` failed before the change: pending were `it-kept` and `it-run`, where only `req-kept` is open.
- `cargo test -p goat2-client-ffi -p goat2-client-core`: 1,796 passed, 0 failed, with umask 077. With umask 002 eight tests of
  `cloud_auth_ffi` fail here, on the base too, because their state folder is then open to the group.
- Clippy for goat2-client-ffi, check-discipline, check-ratchets, check-native-mobile-ratchets and check-surface-parity passed.

NOT RUN at the time of this commit: `Build19ModelSwitchResendTests` on a Mac.

## Not in this change

When two messages without a question are there before the checkpoint is read, Swift still gives the second of two open questions to
the earlier message, by the rule above. This comes from reading `attachAskRequest` and was not reproduced.
