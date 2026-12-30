# Bring to front on Windows

An agent that may use the foreground called `app.bringToFront()`, the window came to the front, and the next input was
still refused with `background_unavailable`. Scroll by position, keys with modifiers and typing into Edge's find bar never
worked for an agent on Windows.

## Cause

The host repeats a refused background input once in the foreground, but only for a run that holds a lease on that window. The
lease needs a confirmed `bring_to_front`. The host knew only the words of the macOS driver (`status`, `activated`, a
`_verified` code). The Windows driver proves the same thing in other words. It reads the front window after the activation
and answers `landed_on_target: true` with `target_hwnd` and `now_fg_hwnd`. The host called that unverifiable, so no run on
Windows ever got a lease. The test for it used a reply that no driver sends.

## Rule

- The reply counts as proof when `landed_on_target` is true and both handles name the same window. That window must also be the
  bound one. Anything missing or different stays unverified.
- The lease does not decide where an input goes. Another app can take the front right after. The Windows driver checks that
  again for every foreground input. Keys and text go out only while `GetForegroundWindow` names the target or a window it
  owns, a wheel turn only if the target is the visible window at that point. If not, it sends nothing.
- It also refuses with `foreground_user_active` when someone used the mouse or keyboard of that machine in the last second.
- Nothing changes for a run without the right to the foreground.

A modifier key now really arrives, so two gaps are closed.

- Ctrl+Esc and Alt+Esc count as system shortcuts on Windows, like Alt+Tab.
- An agent's foreground input never carries the Windows key, because Windows takes that key itself. This holds for the key
  alone, for a chord and for a key held during a click, drag or scroll, also when the call asks for the foreground. The check
  is in `send_input_raw`, which every agent input passes. The steps of a batch stay in the background. In the background
  nothing changed. Alt+Space stays allowed, it opens the menu of the target window.

The host writes the delivery mode and the driver's refusal code of each agent input to its debug log.

## Browser windows

Every input the host sends to a browser window ends the read that proves which element is part of a page. `bringToFront()` is
such an input. Read the window again after it, then act on the new number. The refusal now says so when the named element is
from a read that has ended. For every other element it still names `screen.tab()`.

NOT RUN: scroll, modifier keys and the find bar in the foreground on an unlocked desktop.