// Ported from computerUseSkillFiles.ts @ 25cd07b7ba5 and extended for Windows/Linux parity (WL-405, DF-603).
const COMPUTER_USE_APP_ALIASES = {
  darwin: {
    "com.apple.finder": "Finder",
    "com.kakao.kakaotalkmac": "KakaoTalk",
    "com.apple.preview": "Preview",
    "com.apple.safari": "Safari",
    "com.apple.textedit": "TextEdit",
    "com.google.chrome": "Google Chrome",
    "com.brave.browser": "Brave Browser",
    "com.microsoft.edgemac": "Microsoft Edge",
    "company.thebrowser.browser": "Arc",
    "org.mozilla.firefox": "Firefox",
    "org.chromium.chromium": "Chromium",
    "com.tinyspeck.slackmacgap": "Slack",
    "com.hnc.discord": "Discord",
    "com.microsoft.vscode": "Visual Studio Code",
  },
  win32: {
    "explorer": "File Explorer",
    "explorer.exe": "File Explorer",
    "windows explorer": "File Explorer",
    "notepad": "Notepad",
    "notepad.exe": "Notepad",
    "kakaotalk": "KakaoTalk",
    "kakaotalk.exe": "KakaoTalk",
    "chrome": "Google Chrome",
    "chrome.exe": "Google Chrome",
    "google chrome": "Google Chrome",
    "msedge": "Microsoft Edge",
    "msedge.exe": "Microsoft Edge",
    "microsoft edge": "Microsoft Edge",
    "brave": "Brave Browser",
    "brave.exe": "Brave Browser",
    "brave browser": "Brave Browser",
    "firefox": "Firefox",
    "firefox.exe": "Firefox",
    "mozilla firefox": "Firefox",
    "chromium": "Chromium",
    "chromium.exe": "Chromium",
    "arc": "Arc",
    "arc.exe": "Arc",
    "slack": "Slack",
    "slack.exe": "Slack",
    "discord": "Discord",
    "discord.exe": "Discord",
    "code": "Visual Studio Code",
    "code.exe": "Visual Studio Code",
    "visual studio code": "Visual Studio Code",
  },
  linux: {
    "org.gnome.nautilus": "Files",
    "org.gnome.nautilus.desktop": "Files",
    "nautilus": "Files",
    "dolphin": "Files",
    "org.kde.dolphin": "Files",
    "thunar": "Files",
    "org.gnome.texteditor": "Text Editor",
    "gedit": "Text Editor",
    "org.gnome.gedit": "Text Editor",
    "kate": "Text Editor",
    "google-chrome": "Google Chrome",
    "google-chrome.desktop": "Google Chrome",
    "google chrome": "Google Chrome",
    "chrome": "Google Chrome",
    "chromium": "Chromium",
    "chromium-browser": "Chromium",
    "chromium.desktop": "Chromium",
    "firefox": "Firefox",
    "firefox.desktop": "Firefox",
    "org.mozilla.firefox": "Firefox",
    "mozilla firefox": "Firefox",
    "microsoft-edge": "Microsoft Edge",
    "microsoft-edge.desktop": "Microsoft Edge",
    "microsoft edge": "Microsoft Edge",
    "brave-browser": "Brave Browser",
    "brave-browser.desktop": "Brave Browser",
    "brave browser": "Brave Browser",
    "brave": "Brave Browser",
    "slack": "Slack",
    "com.slack.slack": "Slack",
    "discord": "Discord",
    "com.discordapp.discord": "Discord",
    "code": "Visual Studio Code",
    "code.desktop": "Visual Studio Code",
    "visual studio code": "Visual Studio Code",
  },
};

const screenCodeBrowserNote = (name) =>
  `${name}: for web pages try GOAT's browser first with goat_screen_run and screen.tab() or screen.openTab({ url }). When no tab can reach the page, or the person wants this window used, operate it here. Background accessibility input can drop Korean/CJK composition and the Return that loads a typed address, so read the field back and check the page.`;

const screenCodeElectronChatNote = (name) =>
  `${name}: Electron/WebView app — click-focus the message composer before typing (and use { id } when available); verify draft text with app.observe() or app.screenshot() because readback can report 0 chars. Confirm recipient and exact text with the person first, and pass { send: true } only on the final send action.`;

const screenCodeVsCodeNote = (modKey) =>
  `Visual Studio Code: prefer workspace/file/shell tools over GUI automation when available. In Electron editors, click-focus the active pane before typing (${modKey}+a / ${modKey}+s) and verify text via observe() or screenshot().`;

const SHARED_BROWSER_NOTES = {
  "Google Chrome": screenCodeBrowserNote("Google Chrome"),
  "Brave Browser": screenCodeBrowserNote("Brave Browser"),
  "Microsoft Edge": screenCodeBrowserNote("Microsoft Edge"),
  Firefox: screenCodeBrowserNote("Firefox"),
  Chromium: screenCodeBrowserNote("Chromium"),
};

const SCREEN_CODE_APP_NOTES = {
  darwin: {
    Finder:
      'Finder: rows open with `app.click(n, { action: "open" })`; use arrow keys to select after selecting one item. If opening a folder fails, read the window title to confirm whether it moved before trying again; never resend blindly.',
    KakaoTalk: [
      "KakaoTalk: open a chat by double-clicking its row in the list by number or handle (`app.click(row, { count: 2 })`), then observe that its chat window opened before going on. Enter is refused here except as a requested send, and point clicks are refused, so neither opens a chat.",
      "Opening a chat marks its messages read for the sender. When only reading, use the chat list previews and do not open the chat.",
      'In a chat, use `app.observe({ query: { role: "AXTextArea" } })` to find the message field (labelled "Enter a message" or "Enter public message", or a translation) and its id, distinguishing it from message bubbles. Type with `app.type(text, { id })` and check the draft.',
      'Sending goes to other people: confirm the recipient and the text with the person first. Use `app.press("Enter", { id }, { send: true })` only when the person asked to send that message to that chat.',
      "After sending, observe the chat and confirm the field is empty and the newest bubble contains the exact text before claiming success. If unconfirmed, say so and never send again.",
    ].join("\n"),
    TextEdit:
      'TextEdit: a new document is saved to iCloud as soon as it exists. Close your own document with `app.press("cmd+w")`, click the save sheet Delete button (`{ id: "DontSaveButton" }`), then check the folder.',
    Preview:
      'Preview: zoom shortcuts work in the background: command-plus, command-minus, and `app.press("cmd+9")` to fit. PDF text is drawn, not in the tree; use `app.screenshot()` to read it.',
    Safari: screenCodeBrowserNote("Safari"),
    Arc: screenCodeBrowserNote("Arc"),
    Slack: screenCodeElectronChatNote("Slack"),
    Discord: screenCodeElectronChatNote("Discord"),
    "Visual Studio Code": screenCodeVsCodeNote("cmd"),
    ...SHARED_BROWSER_NOTES,
  },
  win32: {
    "File Explorer":
      'File Explorer: use `ctrl+l` to focus the location bar and double-click or press Enter on a selected row to open folders. Read the window title after navigation to confirm it moved; never attempt elevated/UAC operations.',
    Notepad:
      'Notepad: use `ctrl+s` / `ctrl+a` / `ctrl+w` (not cmd). Windows background typing can ignore the caret or selection, so always observe the field value after typing.',
    KakaoTalk: [
      "KakaoTalk: open a chat by double-clicking its row in the list (`app.click(row, { count: 2 })`), then observe that its chat window opened before continuing.",
      "Opening a chat marks its messages read for the sender. When only reading, use the chat list previews and do not open the chat.",
      'In a chat window, the composer (`Document "RichEdit Control" [id=1006]`) stores its `"메시지 입력"` placeholder inside the text buffer: background `app.type()`/`app.setValue()` (and plain calls even under `bringToFront()`) leave placeholder mode stuck and the Send (`전송`) button disabled.',
      'To activate the composer cleanly: call `await app.bringToFront()`, send one real foreground key (`await app.press("a", undefined, { delivery_mode: "foreground" })`) so `"메시지 입력"` clears, write the exact draft with `await app.setValue({ id: "1006" }, text)`, nudge KakaoTalk\'s edit state with foreground `End` -> `Space` -> `BackSpace` (`{ delivery_mode: "foreground" }`), then `await app.endForeground()` and verify the draft via `observe()`.',
      'Confirm the recipient and exact text with the person first; pass `{ send: true }` only on the final send (`await app.press("Enter", { id: "1006" }, { send: true })`), then observe to verify the composer cleared back to `"메시지 입력"` and the new bubble landed.',
    ].join("\n"),
    Arc: screenCodeBrowserNote("Arc"),
    Slack: screenCodeElectronChatNote("Slack"),
    Discord: screenCodeElectronChatNote("Discord"),
    "Visual Studio Code": screenCodeVsCodeNote("ctrl"),
    ...SHARED_BROWSER_NOTES,
  },
  linux: {
    Files:
      'Files: use `ctrl+l` to focus the path bar and read the window title after navigation to confirm it moved. If AT-SPI omits rows, slice with `depth`/`query` or inspect `app.screenshot()`.',
    "Text Editor":
      'Text Editor: use `ctrl+s` / `ctrl+a` / `ctrl+w` (not cmd). Always observe the field value after typing; on Wayland, if background delivery returns `background_unavailable`, adapt with foreground delivery when permitted.',
    Slack: screenCodeElectronChatNote("Slack"),
    Discord: screenCodeElectronChatNote("Discord"),
    "Visual Studio Code": screenCodeVsCodeNote("ctrl"),
    ...SHARED_BROWSER_NOTES,
  },
};

const __normalizeNotePlatform = (platform) => {
  if (platform === "darwin" || platform === "macos") return "darwin";
  if (platform === "win32" || platform === "windows") return "win32";
  if (platform === "linux") return "linux";
  return undefined;
};

const __note = (kind, key) => {
  if (kind !== "app" || typeof key !== "string" || key.length === 0 || key.length > 8192) return undefined;
  const plat = __normalizeNotePlatform(typeof __platform === "string" ? __platform.toLowerCase() : "");
  if (!plat) return undefined;
  const notes = SCREEN_CODE_APP_NOTES[plat];
  const aliases = COMPUTER_USE_APP_ALIASES[plat];
  const trimmed = key.trim();
  if (trimmed.length === 0) return undefined;
  const lower = trimmed.toLowerCase();
  const sep = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  const base = sep >= 0 ? trimmed.slice(sep + 1) : trimmed;
  const baseLower = base.toLowerCase();
  const name =
    (Object.hasOwn(aliases, lower) ? aliases[lower] : undefined) ??
    (base.length > 0 && Object.hasOwn(aliases, baseLower) ? aliases[baseLower] : undefined) ??
    (Object.hasOwn(notes, trimmed) ? trimmed : base);
  return Object.hasOwn(notes, name) ? notes[name] : undefined;
};
