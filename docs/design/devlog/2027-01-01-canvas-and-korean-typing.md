# Typing into pages that draw or edit their own text

Base: `aee688e6c9`.

## What was wrong

- An agent's double click opened a text layer of GOAT Canvas, and its next `tab.type` reached nothing (`unverifiable`).
  Focus emulation ended with the call that clicked. The page heard a `blur` and closed its editor. Reproduced in Electron
  45.7.0 with the `goat-canvas` bundle in a `<webview>` while the window's focus was on a text field outside it.
- A bitmap canvas has no field, so `Input.insertText` did nothing there and the call still answered `ok`.
- Chromium names a canvas `Canvas`, which the role list does not know, so an observation called it `generic`.

## What changed

- `AutomationFocusEmulation.ts`: emulation stays on between two calls of the agent, for 120 seconds at most. It ends at
  once when the person takes the tab, when the tab closes, when the agent gives it up and when its connection ends.
- Text for a canvas goes out as one key per character. A Hangul syllable is the value of its key.
- `canvas_focus.js` decides in the document of the canvas what takes the text after the click. A field takes it only when
  the canvas opened it, and never a secret field. The canvas, the page or a focused element around the canvas gets keys.
  Anything else is refused. A canvas in a frame answers for that frame, and one that already has the keyboard is held to
  the same rule without a click.
- What had the focus after the click gets all of the text. When the focus moves on the way, by a Tab, the page or the
  person, the rest is not sent. The first versions let text reach a password field (three rounds of security review).
- Typing by point reads the page to see what is there. That read no longer counts as the agent's own look, which it owes
  after a person used the tab.

## Limits

- One call types at most 500 characters into a canvas, because each is a key of its own.
- A canvas that opens its field only on the first key gets that key alone. The next call goes into the field.
- In a tab that is not focused, Electron delivers a composed character only as `keypress`, without `keydown`. A canvas that
  listens for `keydown` alone gets no Hangul there. An editor in the page gets it in every case.
- Chrome and headless browsers that the host drives itself (`goat2-host-screen/src/direct_cdp`) still insert text on a canvas.
- A field without a secret that the page focuses within 100 ms of the click counts as the canvas's own, such as the email
  field of a login that opens just then.
- The element around a canvas can be the host of a closed shadow root with the focused field inside. The page does not show
  that, and keys reach the field. It needs a canvas that keeps the click from moving the focus.
- A canvas in a frame of another process is refused while the tab is not focused, because focus emulation does not reach it.
