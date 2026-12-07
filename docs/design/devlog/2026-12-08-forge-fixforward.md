# Forge parity fix-forward

Baseline `1a31a3aaafe91f29188c1da31a32e0c3db046b17`. Five landed-slice review findings are handled as separate commits.

## GH-04 plural forms

The Russian browser regression failed first for 2 and 21, then all 18 merge-state browser tests passed with locale-aware cardinal categories. All nine catalogs include the category keys.

NOT RUN: final combined gates and remaining GH-25, GH-23, GH-05 and GH-18 slices.

## GH-25 cancellation events

The scheduled-event browser regression failed first because cancellation was offered without an explanation. The UI now explains why unsupported events cannot be cancelled and keeps the existing permitted events available; the focused browser suite passed before adding the two additional permitted-event cases.

## GH-23 fresh hold read

A fake GitHub transport regression first showed the hold read returning clear when a later read contained a full 100-label page. It now refuses an indeterminate hold state; 99 labels still proceed, and 100 refuses without an enqueue mutation.
