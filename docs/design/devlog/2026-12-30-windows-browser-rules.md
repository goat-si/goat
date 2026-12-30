# Browser rules on Windows

`screen.app()` refuses input to web pages and to the address bar of a browser and points to `screen.tab()`. On Windows it
did not know any browser: the driver names an app by the path of its exe, and the list held macOS bundle ids.

The names alone would have blocked too much. The guard proves that an element is not part of a page from the depth of each
row, and the Windows driver leaves unnamed containers out of its tree. So every element would have counted as unproven,
the browser's own dialogs included.

What the pinned 0.87 driver sends, read from Edge, Chrome and Firefox with a local page:

| Part | Row | Rule |
| --- | --- | --- |
| Element in a page | `in_web_content: true` | refused as web content |
| Page | role `Document` | refused as web content |
| Address bar | `Edit` with id `view_<n>` in the main `Pane`, in Firefox `ComboBox` with id `urlbar-input` | refused as address bar |
| Find bar in Edge and Chrome | `Edit` in a second, nested `Pane` | allowed |
| Prompt of a page in Edge and Chrome | inside a nested `Window` | allowed |
| Prompt of a page in Firefox, file dialog | no mark | allowed when the read is complete |
| Buttons and tabs of the browser | no mark | allowed when the read is complete |

A read counts as incomplete when it is filtered or when the driver calls it degraded, which it does for a covered Edge or
Chrome window. An element without a name is never proven. Both are refused as before on macOS.

The programs are arc, brave, chrome, chromium, firefox and msedge, compared by the whole name of the exe. An app that shows
pages through WebView2 runs under its own exe and is not affected. Web apps installed from Edge or Chrome run in the
browser's exe, so the rules cover them, as on macOS.

In Edge and Chrome the address bar is found by its place, in any language: an edit field of the browser's own controls,
right in the main pane of a window with tabs. Checked with real windows in German, Japanese, French and Korean, with and
without the find bar. The labels in English and Korean still count too.

A page must not be able to switch this rule off. Two ways were open and are closed:

- The host reads at most 4096, 1024 or 256 elements. The tabs come after the page, so a large page pushed them out of a
  smaller read and the window no longer counted as one with tabs. A read that was cut now counts as one with tabs.
- The driver writes names with their line breaks, so page text can copy the row of the address bar. A row number that
  appears twice, or not at all, now proves nothing, and input to that element is refused. A page can use this to block a
  browser button for agents, but not to open one.

In Edge and Chrome the row of the address bar comes before the page, so page text cannot add rows above it.

The address bar is found by its label only, in English and Korean, when a second named `Pane` lies above it, when the main
`Pane` has no name, and in popups without tabs.

A browser window is now always read whole. After an input the next plain read asked only for the difference, and the rules
trust only whole reads. So the last step of a file dialog was refused, and reading again did not help.

Text is sent only to an edit field, because in the background the Windows driver posts it to whatever has the focus, which
can be the page. Reads on Windows do not say what has the focus, so input without a named element is refused, and the
message asks for the element.

NOT RUN: Brave and Arc, which are not installed here, browsers in a right-to-left language, and input on an unlocked
desktop.
