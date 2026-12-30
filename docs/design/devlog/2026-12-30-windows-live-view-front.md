# Live view on Windows, wheel and modifier keys

A person who controls a window in live view could not scroll it on Windows, and Ctrl+A or Shift+Home did nothing. The 0.87
driver refuses both in the background with `background_unavailable` and takes them only in the foreground. The host never asked
for that.

## Rule

- The background comes first. Only a refusal with `background_unavailable` that proves nothing was sent lets the same input go out
  once more, in the foreground. An input that was sent, or may have been, is never repeated.
- This applies to wheel turns, to keys held with Ctrl or Alt, and to named keys such as Home, Tab or F5 held with Shift alone.
  The person chose the window and holds control, so there is no further question. The right ends with the control. No foreground right is kept, for the person or for the agent.
- Never in the foreground: the Windows key, and Ctrl and Alt together. Windows takes the first itself, and other apps register
  the second for the whole system. Ctrl+Esc opens the Start menu and is now blocked in live view on Windows.
- All gates are checked again right before the foreground input: stop, pause, lock, app permission and control. The host waits
  for a busy window before that check, so giving back control during the wait stops the input.
- A removed phone loses control at once, also while its connection is busy writing. This covers every live view input.
- Giving back control ends the right at once, although the release itself waits behind the inputs before it. Text typed before
  that still arrives in the background, such as a Korean syllable that the same click commits. Typing that needs the foreground by
  then is not sent, and the person reads that control was given back before it was typed.
- A wheel turn that comes while another input is under way is dropped. None is queued, so none plays after the hand stopped.
- The driver refuses with `foreground_user_active` when someone used that machine in the last second. The viewer reads that
  someone is using the computer. There is no retry, and wheel turns in the next second are dropped.

## Typing after a foreground turn

Measured on an unlocked desktop with 0.87, two rounds, a window with three text boxes and one with a single box:

- A chord and a wheel turn take the keyboard focus from the box when the driver gives the front back, up to about 5 ms after it.
- The driver then posts a plain key to the frame, which drops it, and answers that it was sent. Text is refused with three boxes and
  reaches a single one.
- In the next foreground turn the box has the focus back before the key comes. The selection of Ctrl+A survives.

So the host reads the focus of the window right before each typed input (window_focus.rs). It is a read of Windows, and no message
goes to the app.

- After a foreground turn, plain keys and text go to the front, one turn each and without a try in the background, while no control
  has the focus. With the focus back they go to the background. In the first 100 ms after a turn a found focus does not count,
  because Windows can still be taking it away.
- No key goes to the front in a window for which Windows names no focus, which includes every classic console. The driver asks
  Windows for the active window of the same thread before it types there. For a console that is never the console, so the driver
  refused each key after about 540 ms, measured on an unlocked desktop. Posted keys arrive there without a focus. So typing stays in
  the background, also after a wheel turn, and a chord is refused at once and without a flash. The wheel itself does arrive in front.
- A refusal because someone uses that computer is no turn: the driver refuses before it touches a window.
- A click ends this state when something in the window has the focus after it, or when Windows tells nothing about it. A click on a
  toolbar button or an empty area gives the box no focus back, so typing goes on in the front.
- The state stays with the window. Who gives control back and takes it again can go on typing without a click.
- Nothing is sent and the person reads to click into the text field first when a control had the focus since their last click and it
  is gone without a foreground turn. The next click decides anew, so clicking always helps.
- The first key within 100 ms after a click waits for the focus, because a posted click arrives a little later.
- A focus on the window itself does not count for that message. A console or a game gets a posted key without the focus too.
- A repeat of a held key that comes while another input is under way is dropped, as a wheel turn is. Otherwise a held Backspace
  goes on deleting after it is let go.
- When the driver cannot tell whether an input arrived, the person reads that it is not certain and to look at the window first. This
  happened once in 30 rows: another window took the front right after a Backspace, which had arrived. Nothing is sent again.

The cure belongs in the driver: give the focus back to the box after a foreground turn. The host then finds a focus and stays in
the background by itself.

## Typed characters

The Windows driver presses a character as a key with the held modifiers. The keyboard layout of that computer then decided what
arrived, so / from a German keyboard became ? on a US one. A character typed with a modifier now goes out as that text. A
refusal never brings the window to the front for it.

- Without a modifier a character stays a key press. Terminals always refuse background text, and WPF windows refuse it without an
  element, but both take keys. The driver itself sends the character as text when the layout there has no plain key for it.
- With Shift, every character is text. With Alt, or Ctrl and Alt together, an ASCII letter or digit stays a shortcut. Any other
  character is text: it comes from the Option key of a Mac, such as @ from Option+L on a German one, or from AltGr.
- An uppercase A to Z without Shift comes from Caps Lock. It goes out as text, because the driver presses A as a.
- Some windows, such as LibreOffice, refuse a key in the background but take text. When the driver refuses a plain character there
  and proves that nothing was sent, the host sends it once as text, also in the background and after the same checks.
- The web view sends a typed key as one key event that also carries the text. The host uses the key and ignores that text, so the
  character arrives once. Composed text, such as a Korean syllable, comes as a text event without a key event.

There is no setting for the whole machine that forbids foreground input. The question exists only per agent run.

## What a person at that machine sees

For each wheel turn or key with a modifier the window comes to the front for a moment. After one, each typed key or text does the
same until a click of the viewer gives something in the window the focus. A wheel turn also moves the mouse pointer there. The driver then puts the
pointer and the window that was in front back.

## Limits

- A dropped wheel turn loses its distance. With a window that needs 150 ms per input, 60 turns over two seconds gave 11.
- Without a foreground turn, typing can still be lost without a message when nothing in the window has the focus: no click since taking
  control, or a click on an area that takes none after the focus went away by itself. This is as before. A window that takes its keys
  itself looks the same.
- A window that never shows a focus keeps coming to the front for each key after a foreground turn, also after clicks. A flash is
  better than a lost key.
- Chords such as Ctrl+C and Shift+Home do not reach a classic console, as before live view could use the front.
- Windows Terminal is no classic console. By the code its typing goes to the front after a wheel turn, like in an ordinary window. This
  is not tested.
- Waiting characters are not joined into one turn. A paste is one turn, however long it is, and that time is not measured.
- Alt with a letter opens the menu for only 13 to 18 ms, because giving the front back closes it.
- A wheel turn can get lost although the driver says it was sent: 2 of 17 checked turns in one run, none of 48 in another. The host
  sees no sign of it and does not repeat it.
- A terminal or a WPF window refuses a capital letter or a sign typed with a modifier, and the person gets the refusal. That
  refusal brings no window to the front.
- Caps Lock on the Windows computer still changes a plain letter, because that letter is a key press.
- Polish AltGr+C is blocked, because live view blocks Ctrl+Alt+C as a developer tools shortcut.
- Alt with a sign, such as Alt+. from a Windows keyboard, types the sign and is no shortcut any more.
- macOS and Linux still press a typed character as a key, so with another keyboard layout a wrong one can arrive there.
- The driver call asks once more whether the window answers. A window that gets busy right after the check can still take the one
  input up to two seconds later. The first try in the background has no check after its wait either.
- An input that the driver already has is not called back when a phone is removed.

## Seeing it in the log

The tool, the delivery mode and the refusal code of each input are logged at debug level, without text or titles. This needs both
names: GOAT2_LOG=goat2_host::cua=debug,goat2_host_cua=debug.

NOT RUN: typing after a foreground turn on an unlocked desktop with this rule, Linux and macOS.
