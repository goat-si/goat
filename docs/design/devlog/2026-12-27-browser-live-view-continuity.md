# Browser live view continuity

## Goal

A person who watches a headless browser tab from a phone, the web or another machine can close it, open an address in
it and see it sharply. Headless tabs survive simultaneous opens, a lost session and a detached desktop.

Class C4 (additive wire field, live control). Base: goat2 at b647ab1ddf.

## Baseline

Each point was observed as a failing test before the change.

- The live view gives control back before it closes a tab, but the tab's controller stayed "human", so the headless
  browser refused the person's own close with user_in_control.
- The headless browser answered human_navigate with unsupported_op. The host then opened the address in a new tab, and
  the person lost the page and its control.
- The viewer negotiated HD frames, but frameCap was never sent. The host clamped every browser frame to 960 px.
- A live view of "the newest tab" chose a desktop tab after the desktop had detached and showed nothing, although a
  headless tab was open.
- Five tabs opened at once made five browser contexts, so they did not share cookies. Six tabs opened at once passed a
  limit of two.
- A tab whose session was attached again showed the default viewport while the host still recorded the emulated one.

## Decisions

1. **Close.** byPerson is set by the host only (live_control/close.rs). For a headless tab it passes the takeover gates;
   an agent's close and a tab of the person's own Chrome are refused as before.
2. **Address bar.** human_navigate needs the person's hold on the tab, renews its lease and goes through
   ops_nav::navigate, so address checks and blocked hosts are the agent's. It answers the viewport size.
3. **frameCap.** One optional field on subscribe_preview_frames, the media ticket and live_frame. The host clamps every
   number. HD viewers of one tab share a capture only at the same width, and never with a viewer without the field, so
   nobody gets a wider frame than they asked for.
4. **Older versions.** A host or peer before the field ignores it and stays at 960 px. A desktop before it refuses a
   maxWidth above 960, so the host then sends the width only inside frameCap, and that desktop answers 960 px.
5. **Desktop frames** have the page's CSS width times the viewer's DPR, at most the captured pixels and maxWidth. The CSS
   viewport is still reported apart, and pointer positions map onto it.
6. **Opening tabs.** A place is held under the state lock before the first await, in the table that popups being adopted
   already use. It also names the context, so another open that fails cannot dispose it. One lock per thread lets
   simultaneous opens wait for the shared context. An open that fails or is cancelled takes back its tab, page and
   context.
7. **Emulation** is sent again to the new session. When a part fails, the rest is undone and the record is cleared.
8. **Language.** --lang alone changed nothing a page can see, in chrome-headless-shell and in full Chrome (measured), so
   --accept-lang goes with it: it sets navigator.language and the Accept-Language header. The language is LC_ALL, then
   LANG, else the operating system's: the preferred language on macOS, LocaleName on Windows, /etc/locale.conf or
   /etc/default/locale on Linux. C and POSIX count as not set. Only a well-formed language tag reaches the command line.

## Review

Independent review of 3b30006840: 0 P0, 1 P1, 2 P2. Each finding was reproduced by a failing test and fixed: a cancelled
open left its page and context behind (P1, already so before this change), a 1440 px viewer got the 1920 px frames of
another viewer, and LC_ALL=C hid a LANG that names a language.

Round 2 on 29ca550db1: 0 P0, 1 P1. When closing the page of a failed open got no answer and another tab kept the context,
the page stayed open unseen. Its close is now tried again, up to five times. A failing test came first.

## Verification

See the pull request for the commands and their results on the final head.

- NOT RUN: the macOS and Windows branches of process_locale.rs were not compiled here (Linux machine, no other target
  installed).
- NOT RUN: HD frames of a real desktop app window. The scaling is covered with stand-in images.
