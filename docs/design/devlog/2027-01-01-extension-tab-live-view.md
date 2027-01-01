# The live view of a tab in the person's own browser

A card in "Agents on screen" showed a moving picture of a tab in GOAT browser. For a tab an agent holds in the person's own Chrome or
Aside the host answered `windowGone`, and the card hid itself. The live view only knew the desktop app and the headless browser.

## Decisions

- **Pictures, no screencast.** An agent's tab is usually in the background of its window, and Chrome sends no screencast frames of such a tab.
  A capture works there too. The cards ask for pictures of GOAT browser the same way. `direct_cdp/ops_live/cast.rs` still refuses these tabs.
- **A rest of 500 ms after each picture**, however many views ask. One picture takes about ten calls through the extension.
- **The picture is masked.** GOAT browser shows its owner the plain page (owner 2026-12-16). In the person's own browser the picture hides what an
  agent's screenshot hides, under the same setting. It does not stop the page for that. When what has to be hidden moves during the capture, it tries
  again, and after three tries there is no picture that time.
- **No picture of a payment or consent page**, judged by the address as the extension does for live frames.
- **Only while the owner's consent holds**, which ends with the run. So a view that stays open does not attach the debugger again after the turn.
- **Watching only.** Control, navigation and close from a live view still reach tabs of GOAT browser alone. "The newest tab" is one of GOAT
  browser when there is one, as for whoever takes control of it.
- **A restored window is asked about.** Chrome tells the extension nothing when a window is restored, so the host kept the tab as minimized
  until its page changed. Now it asks the extension again before it refuses. The agent's own clicks profit from that too.
- **A capture for a live view says so** (`effect: "read"`). The extension then leaves its control bar visible, and the agent still has to look at
  the page itself after a hand-back. An older extension hides the bar for each picture, so it blinks in a tab that is in front.
- **The cursor of such a tab is named `tab:chrome:...`.** Clients read an unknown id as a desktop app.

## Known limits

- The debugger stays attached while somebody watches during a run. Without a viewer it is let go after 30 idle seconds.
- A page whose masked parts keep moving, such as a scrolling page with a frame of another site, can have moments without a picture.
- The host names the tabs of a call once it is done. During the first call of a run the web app has no card for the tab yet.
- Tabs the command line of Aside or Ego opened have no live view.
