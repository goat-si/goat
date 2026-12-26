# A person chooses where browser captures hide secrets

Base: `9ec4b97e2f` (`goat2`). Class C4: secret redaction, permissions, a public contract.

## Goal

A person-only setting, `browserCaptureRedaction`, with three modes: `all`, `skip-localhost` (default) and `off`. It covers
agent screenshots, a person's screenshots and annotations, recordings and printed PDFs, in the desktop and the headless
browser. Asked for by the owner on 2026-12-26.

## Decisions

- **Same path as the blocked hosts.** `HostSettings` -> `BrowserPolicy` -> `ScreenBrowserPolicy.captureRedaction` -> both
  browsers. A change reaches open tabs at once.
- **An older desktop is not sent the key.** Its policy parser refuses unknown keys, and with them every tab request. A
  desktop lists `browser_capture_redaction` when it reads the key; without it the key is left out and that desktop goes
  on screening every site. An absent key means `all` in both browsers.
- **The document names its origin.** The mode is decided per frame from `window.origin` in the isolated world, parsed as a
  URL: `localhost`, `127.0.0.1`, `[::1]` or a name under `.localhost`, over http(s). A sandboxed local page has no origin
  and is screened. A frame of another site inside a local page stays screened on the desktop and covered in the headless
  browser, which cannot read it.
- **A filled secret wins over the setting.** The desktop marks the tab, the thread, the origin and the value right before it
  types, so no capture runs between the two. A capture looks for the values of every thread. The desktop remembers
  4,096 values; past that it takes no screenshot, recording or PDF until the app quits, in any mode, because a value it
  no longer knows could show. The mark lasts until the tab closes (tab) or the app quits (thread and origin). The refusal of screenshots on a filled page did not change. The headless browser still refuses secret fills.
- **A known secret on any page brings screening back for that page.** On the desktop that is a value GOAT filled, shown in
  a page or a frame the setting leaves out. In the headless browser it is a value in use in the host (vault and handoff
  values, tokens). There, text that a stylesheet adds has no box to cover, so a page that shows a known secret that way
  is refused in every mode. A frame that another process renders cannot be read, so under `off` it is covered while the
  host has any secret in use.
- **Read again after the pixels.** A setting, a page or a fill that changed during a capture voids it.
- **A running recording goes private in the same turn** a fill starts or the setting changes, until its masks are in place.
- **PDFs follow the same rule.** The document's own origin decides there too, and in the headless browser the page is
  checked for known secrets as it prints, with text that stylesheets add.
- **Every settings message carries the mode**, the default too: a message without it means the host is too old for the
  setting. Three startup wire budgets went up by 16 to 32 bytes for it.
- **Hibernation posters ignore the setting.** They are stored, and a sensitive page has none.
- **A value from a newer build** reads as `all` in the settings file and is refused in an update.
- **Phones show the setting and cannot change it**, like the blocked hosts: `phone_policy.rs` takes both only from the
  computer's own window. Turning it off asks first, turning it on does not.

## Not changed

`observe` and `read_page` text, network logs and evaluate results keep their own masking in every mode. The person's live
view was never masked.

## Verification

- Red first: the sandboxed local PDF, a fill during a print, the value cap, the recording that a stricter setting reaches,
  and the PDF secret that only a print stylesheet shows.
- Independent review of `0d37983d56` found five P1 cases, all fixed after it: the PDF origin, the order of value and
  typing, text from stylesheets, the 250 ms a recording took to follow the setting, and values past the per-thread cap.
- Independent review of `715a40eb7a` found three more P1 cases, all fixed after it with a failing test first: ordinary
  looking values past the app-wide cap, a screenshot that looked only for its own thread's values, and stylesheet text
  in headless screenshots. Two review rounds is the limit, so these last fixes had no independent review.
- NOT RUN: iOS Simulator, Android device, a packaged desktop app, the full CI suite.

## Open gaps

- The desktop does not read text that a stylesheet adds, in any mode. It did not before this setting either.
- The headless case of a frame in another process is tested on the browser's document tree only: the Chrome used for the
  tests renders such frames in the page's own process.
