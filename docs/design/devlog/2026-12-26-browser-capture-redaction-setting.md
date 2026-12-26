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
- **A filled secret wins over the setting.** The desktop marks the tab, the thread and the origin right before it types, so
  no capture runs between the value and its record. The mark lasts until the tab closes (tab) or the app quits (thread and
  origin). The refusal of screenshots on a filled page did not change. The headless browser still refuses secret fills.
- **A known secret on any page brings screening back for that page.** On the desktop that is a value GOAT filled, shown in
  a page or a frame the setting leaves out. In the headless browser it is a value in use in the host (vault and handoff
  values, tokens). A frame of another site in the headless browser cannot be read, so under `off` it is shown unchecked.
- **Read again after the pixels.** A setting, a page or a fill that changed during a capture voids it.
- **Hibernation posters ignore the setting.** They are stored, and a sensitive page has none.
- **A value from a newer build** reads as `all` in the settings file and is refused in an update.
- **Phones show the setting and cannot change it**, like the blocked hosts: `phone_policy.rs` takes both only from the
  computer's own window. Turning it off asks first, turning it on does not.

## Not changed

`observe` and `read_page` text, network logs and evaluate results keep their own masking in every mode. The person's live
view was never masked.
