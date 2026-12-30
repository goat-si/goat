# MOB-7: both native apps take LiveHTML documents, runtimes, styles and sanitizing from the Rust core

## Goal
Delete the Swift and Kotlin builders of LiveHTML documents with their JavaScript, kit CSS and sanitizers. Everything a WebView loads or
runs for a visual comes from `crates/goat2-client-rich/src/live_html/` through `crates/goat2-client-ffi/src/wire_rich_ffi/live_html.rs`.
Without the core nothing is shown.

## Baseline & Audit Evidence
Base: `e8aa2ef5fc` on `goat2` (contains #7941, #7983, #7992, #8001 and #8008).

Two assumptions of the brief did not hold, so the missing parts move to Rust before the copies are deleted.

- Android never loads the Rust document. `LiveVisualWebViewSurface.kt` loads a Kotlin shell and streams patches into a Kotlin runtime.
  `buildLiveVisualDocument` had only tests as callers.
- iOS loads the Rust shell, then sends every patch through the Swift sanitizer (`buildFragmentPatchScript`), also in shipped builds.

| Behaviour | Difference found | Handling |
|---|---|---|
| Content policy | Rust adds `worker-src 'none'` and `webrtc 'block'` to the iOS policy. Android allows `connect-src blob: data:` and has no `webrtc` | the Rust policy counts. `fetch` of a `data:` or `blob:` address stops working in a visual on Android, as on iOS |
| Network lockdown | Swift, Kotlin and Rust hold the same old text. The host and the web also block `WebTransport`, `WebSocketStream` and the fresh window of a child frame | Rust embeds `crates/goat2-host-assets/src/assets/sandbox_lockdown.js`, the text the host and the web use |
| Declarative shadow roots | the frame guard of that lockdown needs `shadowrootmode` renamed, as the host does | the Rust sanitizer renames the attribute |
| Bridge secret on Android | readable in the `<script>` of the shell | the script removes itself before other code runs |
| Sanitizer | Swift works tag by tag and keeps nested and unclosed tags. Kotlin does not sanitize artifact pages, except for refresh tags | the Rust sanitizer runs on every document and every patch of both apps. The checks of the Android runtime on the parsed nodes stay behind it |
| Streamed event handlers | iOS keeps `on...` attributes on nodes added before the visual is finished | removed until the final patch |
| Limits | Android cuts an unfinished visual at 256 KiB on its way to the page | Rust refuses it with `too_large`. The card already shows the notice at that size |
| `html.render` pages on Android | up to 4 MiB, unknown to Rust | new surface `host-render` with that limit |
| Chart runtime | the copies of both apps contain the canvas sizing fix of the web (`93bfb23966`), `goat_viz_chart_runtime.min.js` of the host does not. iOS draws labels at 12 px, Android and the web at 11 px | Rust gets the text of the apps with 12 px and adds it when the text needs it. The stale file of the host is not used and not changed here |
| Kit CSS | Android has every class of the web kit. iOS lacks 43 of them (callouts, bars, steps, badges and more) and has four names of its own | one kit in Rust: the web kit in its layers, plus the names of iOS. Styles of the author win on both |
| Theme variables on iOS | several names of the web kit are missing, and `--destructive-foreground` is white | `LiveHtmlThemeTokens` gives the names and meanings Android gives |
| Script addresses | Android removes `javascript:` addresses from links and forms, iOS only from SVG links | the Rust sanitizer removes them everywhere |
| Raw text elements | none of the copies knows that a browser with scripts reads `<noscript>`, `<noembed>`, `<noframes>` and `<xmp>` as raw text, so markup could hide there | Rust removes the first three, which never show, and reads `<xmp>` as text |
| Links with `@` in the path | the Rust bridge refuses them, so a tap does nothing on iOS | only an `@` in the host part is refused. The app checks the address again |
| Artifact pages | iOS builds its own page when a chart or `goat.` is used. Android always builds its own | Rust adds the chart runtime, light chart colors and the bridge of the platform |
| Saved visuals | each app writes its own page | the Rust document, with a `title` option |

## Decisions
Made by the lane.

- `rich_build_live_html_document_json` keeps its shape and gets the surfaces `stream-shell` and `host-render` and the option `title`. The new export
  `rich_build_live_html_script_json(fragment, options)` returns the scripts the apps run: `lockdown`, `isolated-bridge`, `early-errors`,
  `theme`, `visibility`, `patch` (iOS) and `shell-patch` (Android). `isolatedBridgeScript` leaves the document answer.
- The minified chart runtime is in `assets/generated/`. It is the text of `vizChartRuntime.ts` with labels of 12 px.
- JavaScript and CSS live as files in `live_html/assets/`. Each script is a function that Rust calls with JSON literals. No text is replaced in it.
- The apps keep their own way of patching. iOS runs a script in its isolated content world. Android has a page runtime behind its bridge.
- Stays native because Rust has no part in it: WebView settings, message parsing with the secret, touch checks, height steps, crash recovery,
  the pool, colors of the design system, and `extractHtmlRenderVisualFragment`, which reads pages the host stored.
- Without the core: no document, no script, navigation blocked.

## Work
1. Rust: assets, shell, scripts, chart detection, surfaces, inline tests.
2. iOS: delete `LiveHtmlDocumentBuilder.swift`, `LiveHtmlArtifactDocument.swift`, `LiveHtmlTagStripper.swift`, the sanitizer, policies and
   navigation copy in `LiveHtmlSecurityPolicy.swift`, the CSS writer in `LiveHtmlThemeTokens.swift`, and `augmentLiveHtmlDocument`.
3. Android: delete `LiveVisualRuntimeCoreJs.kt`, `LiveVisualRuntimeFeaturesJs.kt`, `LiveVisualKitCss.kt`, the page builder in
   `LiveVisualPage.kt`, the shell and CSS in `LiveVisualDocumentBuilder.kt`, policies, patch and chart helpers in `LiveVisualProtocol.kt`, the theme
   script in `LiveVisualTheme.kt`, and `assets/live_visual/chart_runtime.js`.
4. Tests: security checks move to Rust or to the lists of tests that run with the core. Tests of deleted text are deleted once Rust covers them.
5. Checks on mac-studio (iOS) and lidge (Android), review, screenshots, pull request.

## Review
- Plan audit by gemini-4-hydrogen at high effort: GO-WITH-FIXES. Its four P0 findings named parts of the Swift and Kotlin copies that Rust lacked:
  the newer chart runtime, height, reveal and error reports of the isolated bridge, `window.goat`, and removing the Chart.js tag. All are in the
  port. Also taken: raw text elements, `javascript:` addresses, captured built-ins in the Android bridge, no nonce in inline documents.
- Not taken: `isolatedBridgeScript` in the document answer, because the app needs that script before a document exists. Frames in the MCP mode of
  `LiveHtmlWebView`: no caller uses that mode, and `ThreadMcpAppDocument` shows MCP apps without these scripts.
- Code review by gemini-4-hydrogen at high effort of `8ee6ac161b`: NO-GO with two P1 findings, both fixed. The Android runtime looked for the
  theme style under its old id, so a change between light and dark kept the old colors. An SVG artifact between 256 KiB and 1 MiB stayed
  blank on iOS, because the patch had the limit of a visual in a chat. `patch` now takes the surface, and a refused patch shows the notice.
- Its P2 is fixed too: without the core iOS shows the error at once and does not rebuild the web view three times.
- Not taken (P3): while a visual streams, a tag inside `<xmp>` shows as `\3C`. The final patch shows it as written.
- Second round on `de6973f7ae`: the fixes are complete, but NO-GO with a new P1, fixed. Android put an SVG artifact into the interactive
  shell, where its scripts ran. It did so on the base too. It now loads the SVG document of Rust, whose policy allows no script, and loads it
  again when the theme changes. An SVG artifact gets the theme and styles any other SVG gets.
- Left open (P3): on Android a finished visual that ends inside an emoji stays blank, because Rust cannot take half a character. On iOS an error
  banner can stay when the same artifact page gets a new text that is too large, and closing the banner without the core shows the spinner again.
- Third round on `eb241872b4`: NO-GO with one P1 and one P2, both fixed. A reloaded SVG was shown before it had loaded, because the view kept
  the ready state of the page before. The rule that lets a page saved on the web scroll had been removed with the SVG rules and is back.

## Verification
The counts of the final commit are in the pull request.

- iOS on mac-studio without the core as in `native-ios.yml`, with the core only `rust-list-tests.txt`, and the whole package with the core compared
  with the base.
- iOS in a real WebKit view with the core (a test that is not committed): streaming without scripts, nodes kept by the final patch, scripts run
  once, chart, tabs, theme change, lockdown, no handler or secret in the page world, a frame made by a script removed, prompt and link.
- Android on lidge without the library, and with it only `rustListTestPatterns`.
- NOT RUN: `Build26NewTaskListInboxTests.testALinkIn...` (3 tests). They hang on this Mac, on the base too.
- NOT RUN: a paired simulator or emulator.
