// Ported from computerUseSkillFiles.ts @ 25cd07b7ba5.
const COMPUTER_USE_APP_BUNDLE_IDS = {
  "com.apple.finder": "Finder",
  "com.apple.systempreferences": "System Settings",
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
};

const screenCodeBrowserNote = (name) =>
  `${name}: for web pages use GOAT's browser with goat_screen_run and screen.tab() or screen.openTab({ url }). Background accessibility input can drop Korean/CJK composition and the Return that loads a typed address; keep the app target for the browser's own windows and dialogs, such as permission prompts.`;

const SCREEN_CODE_APP_NOTES = {
  darwin: {
    Finder:
      'Finder: rows open with `app.click(n, { action: "open" })`; use arrow keys to select after selecting one item. If opening a folder fails, read the window title to confirm whether it moved before trying again; never resend blindly.',
    "System Settings":
      'System Settings: click a sidebar row to open its pane; `app.press("cmd+[")` goes back. Panes load lazily: wait for a control of the new pane, such as `app.waitFor({ name: "Software Update" })`, before acting. Never change privacy, security or account switches unless the person asked for that exact change.',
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
    "Google Chrome": screenCodeBrowserNote("Google Chrome"),
    "Brave Browser": screenCodeBrowserNote("Brave Browser"),
    "Microsoft Edge": screenCodeBrowserNote("Microsoft Edge"),
    Arc: screenCodeBrowserNote("Arc"),
    Firefox: screenCodeBrowserNote("Firefox"),
    Chromium: screenCodeBrowserNote("Chromium"),
  },
};


const __note = (kind, key) => {
  if (kind !== 'app' || __platform !== 'darwin' || key.length === 0 || key.length > 8192) return undefined;
  const name = COMPUTER_USE_APP_BUNDLE_IDS[key.toLowerCase()] ?? key;
  return Object.hasOwn(SCREEN_CODE_APP_NOTES.darwin, name) ? SCREEN_CODE_APP_NOTES.darwin[name] : undefined;
};
