# Card fill skips gift cards, and page logs cannot fill the host's memory

## Goal

1. A saved payment card never goes into the gift card, loyalty, rewards or discount card, coupon, promo or voucher
   fields of a checkout. One field for "credit or gift card" and ordinary checkouts are filled as before.
2. What a page writes to its console, or throws, takes a bounded amount of memory in the host.

## Baseline

Base `404f735b81`. Observed with the new tests on the old code:

- In a real Chrome, a checkout that asks for a gift card first got the payment card's number in `giftCardNumber` and its
  security code in `gift-card-security-code`. The payment fields after them stayed empty.
- A console string of 300,000 bytes reached the event queue whole, and so did one inside an `Error` preview. The queue
  has no limit, and one message from the browser may be 64 MiB.
- The log ring cut a line to 16 KiB but kept the memory of the whole line.

## Decisions

- Each attribute (every `autocomplete` token, `name`, `id`, `placeholder`, `aria-label`) is judged alone. A field is
  skipped when the word stands right at the card part ("gift card number", "cvv_gift"), or when the attribute ends in
  coupon, promo or voucher. This also overrules `autocomplete="cc-number"`.
- "Rewards credit card number" is a payment card, because another word stands between.
- In a `name` or `id`, words before order, checkout, purchase, cart, basket, billing or page name the page:
  `gift-card-order-card-number` is filled.
- "Store credit or gift card" is skipped, because that credit is a balance.
- An event is cut where it is made (`CdpEvent::new`), so the browser's own connection and the Chrome extension share
  one place. The extension cuts before it sends.
- A string keeps 64 KiB (64 Ki UTF-16 units in the extension). One event has 1 MiB in total. After that a long string is
  left out whole, because a shorter cut could show a part of a secret that masking no longer recognizes.

## Review

One independent Opus review of the plan found three P1 problems, all in the first version of the rules: names it
missed, many small values that passed the limit, and a cut inside the visible part of a line. All three are fixed and
have tests.

An independent Opus review of the code found one P1: labels such as "Gift/Store Card Number" and "Loyalty points card
number" were still filled. A text for people may now have up to three other words between the kind of card and the card
part. The second round found no P0 or P1. Its cheap P2 findings (long whitespace, "optional" and "required",
"loyalty/rewards", "major credit") were fixed after it and are covered by tests, not by another review.

## Open gaps

1. `ops_logs.rs` cuts a line at 16 KiB before it masks it. When a long `data:` URL before the cut is shortened, half
   of a card number or password at the cut can be shown. This was so before. Next step: remember that a line was cut and
   hold back its end when it is read.
2. The desktop has its own field matcher and console path under `apps/desktop/src`. They wait for P0-08b.
3. Text of a `<label>` is not read. A gift card field whose own attributes say nothing about it is still taken for a
   payment field. The words are English only. "Card number (Starbucks Rewards)" is also still filled.
4. Expiry and holder name are not checked for gift cards.
5. Some payment fields now stay empty: texts that rule gift cards out ("no gift cards"), lists with another kind of
   payment between ("Credit card, PayPal or gift card number"), and ids such as \`gift-shop-card-number\`.

## Verification

The pull request body lists the commands and results.

Observed: `shot_browser_tests::pixels_of_every_delivered_picture_click_drag_and_scroll_the_right_element` ends at its 60
second limit on a busy machine. With two busy loops on four cores it failed in 2 of 2 runs on the base and in 2 of 2
with this change. Without them both take about 80 seconds in all. It failed in the last full run and passed in the one
before.

NOT RUN: Windows and macOS builds, a packaged app, the packed extension in a real Chrome.
