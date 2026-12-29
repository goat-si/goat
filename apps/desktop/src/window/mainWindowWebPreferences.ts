// The desktop scheme enables codeCache. Bypassing the heat check caches the bundle on first load.
export function mainWindowWebPreferences(preload: string): Electron.WebPreferences {
  return {
    preload,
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
