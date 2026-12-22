# iOS: reconnect after a host restarts

## Goal

A phone running the native iOS app recovers on its own when a paired machine, or a machine reached through
a hub, shuts down, updates or restarts. Pull-to-refresh recovers a stuck connection. Neither needs the app
to be force-quit.

## Baseline & Audit Evidence

- Base: ecf48e4289, 2026-12-22. Reported from a real phone (owner): after a host update or reboot nothing
  updates, also after a pull, until the app is force-quit.
- Causes, from the code at the base:
  1. Every Pen close with 4401 marked the machine as revoked until relaunch. Pen also sends 4401 while GOAT
     on the machine restarts. Only the refusal reason "unlisted" means the phone was removed.
  2. Pull-to-refresh rebuilt the snapshot. It skipped a machine with a backoff timer, a dial in flight or a
     socket that only looked connected.
  3. A socket was probed only when the app came to the foreground. Pen notices a silent link after 60 s, and
     on a relay it hears the relay rather than the host.
  4. The watchdog for stuck dials ran only with no socket at all, so a second online machine hid them.
  5. A hub ends a relayed thread with remote_unreachable after three redials. The app logged it and kept
     counting the thread as subscribed.
- Found on the way: a pairing cancelled during its dial left the Pen handle open, and a pairing after a
  failed Keychain read at startup replaced the saved machine list.
- The relay closes a phone's sessions when its host goes away or is replaced, so nothing changed there. The
  Rust core also latches every 4401 of a live session. Its fix is separate work.

## Decisions

- In the foreground, a socket that was silent for 20 s is probed and replaced after 8 s without a frame.
- A pull redials what is down, replaces dials older than 3 s and probes live sockets. A socket that answers
  is kept with its turns and calls. The spinner is held for 8 s at most.
- A 4401 without "unlisted" counts as a lost connection. After "unregistered" the phone redials at least
  every 5 s, as the React Native app does. The Rust latch is cleared before each dial.
- A relayed thread or bot chat on screen subscribes again after 1 s doubling to 30 s, and at once when its
  machine is back. Other relayed threads subscribe again when they are opened.
- Only the pull itself recovers connections. List actions such as rename or arrange refresh without it.
- Machines the startup read missed stay in the saved list. While the list is unreadable nothing is written.

## Branch & Commits

goat2_ios_b23_l7_host_reboot_reconnect: 041e9099e5, afc66f2b84, 14c6e15367, f1c43d9df5 and follow-ups. Two
one-line hooks (Transport close code, Threads pull-to-refresh) and two fixture lines are in files of other
lanes and land with the Build 23 integration. Until then a 4401 recovers only on a return to the foreground,
and the pull is not wired.

## Verification

- Red first: 13 of 14 recovery tests failed with the new method names bound to the old behaviour. The 14th
  guards that an unlisted phone stays blocked.
- Full macOS suite, failing tests: 68 on the base, 64 to 66 on the branch. Of the tests that failed only on
  the branch, testOfflineOutboxAutoDrainsOnReconnectWithoutManualRetry is intermittent on the base too
  (25 repeats: 3 failures on the base, 1 on the branch). Two voice tests each failed in one run and passed
  in others. They were not repeated on the base.
- Simulator build with the Rust bindings and the integration hooks: succeeded.
- Independent review of f1c43d9df5: no P0 or P1. Its four P2 findings are fixed after it, three of them red
  first. The fixes themselves had no second review.
- NOT RUN: a real host restart against a simulator or phone.
