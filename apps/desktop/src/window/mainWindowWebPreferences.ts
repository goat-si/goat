/**
 * webPreferences of the app's own windows (guest <webview> and preview windows set their own).
 * v8CacheOptions "bypassHeatCheck": V8 writes code cache for the app bundle on the first load instead of only after
 * a script has run hot several times, so the next launch compiles less. The bundle is served from the desktop
 * scheme registered with codeCache (electron/ElectronProtocol.ts).
 */
export function mainWindowWebPreferences(preload: string): Electron.WebPreferences {
  return {
    preload,
    // Enable normal background throttling by default; active recording/screencast holds disable it temporarily.
    backgroundThrottling: true,
    contextIsolation: true,
    nodeIntegration: false,
    sandbox: true,
    webviewTag: true,
    // Guest fullscreen propagates to the embedder; both must opt out to keep it inside the webview.
    disableHtmlFullscreenWindowResize: true,
    v8CacheOptions: "bypassHeatCheck",
    // Electron spellchecks by default (Hunspell on Windows/Linux, NSSpellChecker on macOS) and underlines Korean,
    // identifiers and CLI flags in the composer. With this off, a spellcheck="true" attribute cannot turn it back on.
    spellcheck: false,
  };
}
