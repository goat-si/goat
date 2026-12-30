# One sensitive-data list, and accessible names without typed text

## Goal

The host, Desktop, the web card and the Chrome extension read the same lists of secret field labels, protected hosts and
special-use addresses. A Desktop observation shows no text that a page draws as dots, and no name Chromium built from what a
person typed in another field.

## Baseline & Audit Evidence

Base `eddded590c5efaf96e82baa2a4b242678da3cf94`, observed on 2026-12-31. The branch was moved onto `d0a376bfad` before the pull request.

- `apps/chrome-extension/src/ipHostPolicy.ts:180` took `192.0.0.0/24` and `198.18.0.0/15` for public addresses. The host
  (`crates/goat2-host-screen/src/direct_cdp/egress.rs:44`) and Desktop (`apps/desktop/src/preview/automation/egressGuard.ts:31-58`) refused them, each from its own table.
- The shared label pattern missed "Security code", "csc", "Private key", "Card number" and "비번". The host's list had no
  Chinese or Japanese label.
- Hosts and paths had copies in `pierce/origin.rs`, `redact.rs`, `oopif.rs`, `passkeys/policy.ts` and
  `secretRequestPresentation.ts`.
- `apps/desktop/src/preview/automation/ObservationDraftBuilder.ts:480` checked `-webkit-text-security` on fields only. Chromium lays such text out as one dot per
  character, so page text gave away its length, and a mock with raw layout text showed the words.
- Red first: 16 addresses in the extension, `192.0.2.1` on Desktop, three label-trace tests, the dotted-text test and the
  label table failed before the change.

## Decisions

- `sensitive-surfaces.json` and `network-ranges.json` hold the data. Rust reads them through `surfaces.rs` and
  `network.rs`, TypeScript through `surfaces.ts` and `sensitiveLabels.ts`. `blocked_hosts.rs` in goat2-host-secrets keeps its
  own list with rule scopes, and a host test compares it with the JSON.
- The address table is the union of the three old ones and the other IANA special-purpose blocks. An IPv4 address inside a
  mapped, NAT64 or 6to4 address decides on the host and Desktop. The extension refuses every mapped and NAT64 address, as before.
- Raw `Accessibility.*` answers show ordinary field values by design, so the label trace runs where the observation is built.
- A name read from a label or from contents that hold a field stays only when it equals the text shown around the field, white
  space aside. This keeps "Email" and "Other" and drops "Email someone@example.com".
- For a hidden part of the page the accessibility tree does not say that a field is one, and leaves a hidden rich editor out while
  keeping its text. Desktop therefore withholds the typed fields of the DOM snapshot and everything inside them.
- Dotted text is masked in the observation in any amount. At most 16 short texts for each document are remembered to mask echoes,
  because the masking memory of a thread is bounded and refuses everything once it is full.
- A field is still judged by its original name. Only the name shown is dropped, and `aria-label`, `title` or `alt` replaces it. A
  `title` may repeat dotted text, so it is not used in a document that shows some.
- `@goat2/client` may import only the contracts in `src/`, so the web card passes the protected hosts in.
- The extension's copy of the password mask is deleted. `debuggerCommandExec.ts` imports the shared one through a subpath, since
  the package root would bring every shared module into the extension.
- Changes in `packages/secret-redaction/`, its two Rust readers and `goat2-host-secrets` now also select the tests of
  `goat2-host-screen`, which enforces the lists.

## Verification Proofs

On macOS arm64, with the changes of this entry:

- Pages in headless Chrome through the production snapshot, AX and builder path: no dotted or typed text in the draft, an iframe
  included. Names from plain, wrapping, image, SVG title and hidden labels stayed. With ten kinds of field in six kinds of hidden
  container, Chromium put typed text into 128 names, and none reached the draft.
- The first review of the finished change failed it: buttons and links named by an SVG "title" lost their names. That and its other
  findings on names are fixed, each with a case that failed before. The review of the address and host side passed. It compared the old and new
  decisions for more than 280,000 addresses, and every difference is a public address that is now refused.
- The suites of secret-redaction (654), browser-core (145), chrome-extension (146) and client (3,339) and the web card tests (56): passed.
- `cargo test -p goat2-secret-redaction -p goat2-host-screen`: every test passed in at least one run. Three tests need a temp
  folder without a symlink, and one needs a short path for its socket. `routes_mock_change_abort_and_hold_requests_of_a_real_page`
  fails now and then with a float parse error: 2 of 20 runs on the base and 1 of 20 here, side by side.
- Desktop: 1,900 passed, 3 failed. The same three (`cliShim`, `updaterSecurity`, `ScreenTabChromium`) fail on the base. An iframe
  upload test in `DesktopFormsChromium` fails now and then on both.
- clippy, layers, ratchets, frontend layers, CI selector tests, the extension bundle lint and the Desktop build: passed.

NOT RUN: Windows and Linux builds outside CI, a packaged app.

## Open Gaps

- A label that is not laid out (`display: none`) has no computed style in the snapshot. If it is also styled as dots and
  referenced by `aria-labelledby`, its text still names the element.
- A proxy that answers DNS with addresses from `198.18.0.0/15` makes the extension refuse public sites, as the host and Desktop
  already did.
- `observe.js`, the page script of the host engine, still returns text drawn as dots outside fields. The page-script lane owns it.
- A label that also holds a drop-down list or an element with its own `aria-label` can still cost its field the name.
- An element that only the style `-webkit-user-modify` makes editable is not known as a field while it is hidden.
- The masking memory lasts for the whole thread. A page that shows 16 new dotted texts in more than a hundred observations
  still fills it, and page text is refused from then on, as with values of secret fields.
- `egressAddress.ts` keeps the private ranges a person's own LAN page may reach. That is another rule.
