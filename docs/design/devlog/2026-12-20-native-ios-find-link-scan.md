# Native iOS: Find's image and link strip in one pass (P19G-03)

Lane S6 (thread chrome), branch `goat2_nt_ios_s6p_find_scan`, base `goat2_native_ios_trunk` `57b4a7e21b`.

- Problem: Find strips markdown images and links with RN's patterns (`conversationFindMatches.ts:41-42`,
  `!\[([^\]]*)\]\([^)]*\)` then `\[([^\]]+)\]\([^)]*\)`). From every start they rescan the rest of the line for `]`
  and `)`, so one long line of unmatched `[` or `![` costs time quadratic in its length. RN has the same pattern; the
  coordinator reports it to the RN owner.
- Change: `ConversationFindLinkStripper` scans UTF-16 code units, the unit the patterns match. One backward pass
  records the next `]` and `)` after each position, so each start is a lookup. The patterns have one way to match at a
  start (the label runs to the first `]`, a `(` follows, the target runs to the first `)`), so the scan keeps their
  matches exactly.
- Proof: `ConversationFindLinkStripperTests` compares the scan with the old patterns on 5,000 seeded random strings
  (images, links and the chain) and counts reads on 20,000 and 200,000 unit lines of `[`, `![` and `[a](` (no
  clock). Red before the lookup: 50 to 200 million reads on the 20,000 unit lines against a 4n budget.

NOT RUN: a live host.
