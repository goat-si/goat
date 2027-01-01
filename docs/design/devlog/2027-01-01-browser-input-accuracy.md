# Browser input accuracy: typing at the end, and a set value that is what it says

## Goal

`tab.type(text, target)` adds to the end of a field. `tab.setValue(target, text)` leaves the field with exactly that text, and
says `confirmed` only when it does. This holds in the built-in browser and on the shared direct path, which the headless
browser and the Chrome extension use.

## Baseline & Audit Evidence

Base: `aee688e6c9`.

- Observed in Chrome 157, both engines: four `type_text` calls of ten characters on a 120 px field left
  `AAAAAAABBBCCCDDDDDDDDDDCCCCCCCBBBBBBBAAA`. The click that focuses a field lands on its center and leaves the caret there.
- Reported: about 2 of 30 `setValue` calls in the built-in browser mixed the old and the new text and said `confirmed`.
- Observed: the old Desktop path sent select-all, Backspace and the text as separate inputs. In a field that drops its
  selection after select-all, it deleted one character, put the new text in the middle of the old, and said `confirmed`. The
  text has the shape of the reported one.
- Observed: the old path had no mix in 300 calls on a plain field in headless Chrome. What drops the selection in the built-in
  browser is not known. The new path does not depend on it.
- Observed: `confirmed` meant that the value had changed. The direct path answered so for a field that changed the text to
  upper case.

## The contract

One page script does this for both engines, `packages/browser-core/src/page-scripts/replace_field.js`. An engine that adds
its own input path has to follow it.

1. `type_text` with an element or a selector: click, check the focus, call the script with `{key, phase: "ends"}`, then
   insert. Only the answer `ok` lets the text go out. Without a target, and at a point, the caret and the selection stay as
   they are.
2. `set_value` into an editable element: `{phase: "looks", secrets: true}` before the click, the click, then
   `{phase: "marks", secrets: true, first}`, one insert over the selection, then `{phase: "took"}`. `key` and `text` are the
   same in every step. `first` is the text up to the first line break or tab, for an editor that gets those as keys.
3. `set_value` into an input or textarea on the direct path: `set_value_by_id.js` with `key` writes the value in the page,
   then `{phase: "took"}` with the same `key` reads it back. Nothing is clicked.

| The script says | Outcome of `set_value` |
|---|---|
| `ok` | `ok`, `{matches: true}`, `confirmed` with `observed:value_matches` |
| `differs`: the page formatted or cut the text | `ok`, `{matches: false}`, not confirmed |
| `not_replaced`: the old text is still there, alone or around the new one, or the field is empty | `unknown lost_channel` |
| `gone`: the field or its page left | `ok`, without `matches`, not confirmed |
| A dialog is open | `ok`, without `matches`, not confirmed |

## Decisions

- A target always means the end of the field, also when the field has the focus already. A click before a `type` leaves the
  caret in the middle, so an existing focus says nothing about where the text should go.
- The actual text is not in the answer. `matches: false` comes with the note to read the field, and observing applies the
  rules for secrets.
- `set_value` may still write a secret field, as before. `type_text` with `replace` still refuses one.
- An editor shows the gap between paragraphs as empty lines, so the number of line breaks in a row is not compared there.
- A code editor (Monaco, CodeMirror, Ace) and a target that is no text field itself still take select-all, Backspace and keys.
  They do not tell what they hold, so `set_value` confirms nothing there. `type_text` leaves the caret of a code editor alone.
- The test browsers start with `--password-store=basic`, as the product's own does. Without it, a Linux desktop with a locked
  keyring holds their first request forever.

## Open Gaps

- `paste` with a target still pastes where the click landed.
- A page that puts text of its own around the new one, which is also all that the field held before (`$` and `$100`), answers
  unknown. The text alone does not tell this from a mix.
