# Desktop and web in the visual language of the native apps

Owner decision, 2026-12-24. Base: goat2 e63a9752aa. The canon is DESIGN.md §2.1, §2.2, §2.3, §5.1, §5.2 and §8.1 of the same commit.

## Why

A comparison of 61 desktop surfaces with t3code and the two native apps showed that colours, icons and the window frame are already GOAT's own. What still felt foreign was the first screen, grouped boxes darker than their page, and the same control drawn in many ways: eight kinds of tab, three kinds of selected row, 16 corner values.

## What must not change (owner, same day)

- The layout of a coding tool stays as it is: conversation, work log, diff, terminal, browser, command palette, pull request detail.
- The thread details card stays a floating card at the top right, with the same rows.
- The strip under the composer on a new chat stays one attached strip. It never becomes a row of chips.
- The "Worked for" line keeps its text, its chevron and the line below it.
- The right panel uses the full height of the window, up to the top row.
- No new pills. See DESIGN.md §2.3.
- Order of controls, shortcuts and behaviour (DESIGN.md §1.1).

## Work

| Lane | Owns |
|---|---|
| A foundation | tokens in app.css and index.css, palette scope, components/ui/*, popup/*, the shared segmented control and every call site of a local copy except pull requests, the selected row, focus and link colours |
| B first screen | new chat headline and face, title of the right panel start screen, folder icon in the breadcrumb, English words left in the Korean thread view |
| C conversation | corners of composer, attached banners, person's bubble, question, approval, plan and tool cards, in threads and in bot chat |
| D lists and card pages | thread and bot rows, GroupedCard, settings, usage, inbox, fleet, memory, bot inspector, empty states |
| E bot faces | eyes and mouth at the edge during a turn, near-black member bots in dark mode |
| F pull requests | the five groups of switches in the pull request toolbar |

Integration branch: feat/desktop-native-parity.

## Status

Contract commit only. The code still has to follow. NOT RUN: tests, type check, build.

