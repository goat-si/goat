// The preload every browser <webview> guest runs (main.ts forces it in will-attach-webview). Lifted from GOAT v1
// @ 916b5ccc1b2: apps/desktop/src/preview/HumanInputGuest.ts:1-27 (verbatim body) and the PickPreload.ts parts
// slice 1 needs: the page-unhandled shortcut listener :197-220 and the thumb-button replay :222-245 (without the
// recording cursor, slice 2). v1 bundled these into its pick preload; GOAT 2 has no picker yet, so this is the
// whole guest preload.
// Self-contained: a sandboxed preload can require only electron, so the GuestProtocol.ts channel names are
// inlined here; preview/guestPreload.test.ts asserts they equal GuestProtocol.ts.
const { ipcRenderer } = require("electron") as typeof import("electron");

const HUMAN_INPUT_CHANNEL = "preview:human-input";
const POINTER_DOWN_HOST_CHANNEL = "preview:pointer-down";
const PAGE_UNHANDLED_SHORTCUT_CHANNEL = "preview:page-unhandled-shortcut";
const THUMB_PRESS_CHANNEL = "preview:thumb-press";

// HumanInputGuest.ts
const reportHumanPointerInput = (event: PointerEvent): void => {
  if (!event.isTrusted) return;
  // The guest does not always take focus on a click, so the host's webview
  // `focus` event can't be relied on to dismiss open menus and popovers.
  ipcRenderer.sendToHost(POINTER_DOWN_HOST_CHANNEL);
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, {
    kind: "pointer",
    x: event.clientX,
    y: event.clientY,
    button: event.button,
  });
};

const reportHumanKeyInput = (event: KeyboardEvent): void => {
  if (!event.isTrusted) return;
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, {
    kind: "key",
    key: event.key,
    code: event.code,
  });
};

window.addEventListener("pointerdown", reportHumanPointerInput, true);
window.addEventListener("keydown", reportHumanKeyInput, true);

// PickPreload.ts: page-first shortcuts (find, zoom) reach the app only when the page leaves them alone.
window.addEventListener(
  "keydown",
  (event) => {
    if (
      !event.isTrusted ||
      event.repeat ||
      event.isComposing ||
      !(event.metaKey || event.ctrlKey || event.altKey || /^F\d{1,2}$/u.test(event.key))
    )
      return;
    // Let the guest handle the chord before deciding whether to forward it.
    setTimeout(() => {
      if (event.defaultPrevented) return;
      const { key, code, ctrlKey, metaKey, altKey, shiftKey } = event;
      ipcRenderer.send(PAGE_UNHANDLED_SHORTCUT_CHANNEL, {
        key,
        code,
        ctrlKey,
        metaKey,
        altKey,
        shiftKey,
      });
    }, 0);
  },
  true,
);

// PickPreload.ts: main swallows mouse back/forward so the app does not navigate; the guest replays the press
// as human input. v1 also drew the press and its release on the recording cursor (slice 2), which is all
// the release was used for.
ipcRenderer.on(
  THUMB_PRESS_CHANNEL,
  (_event, phase: unknown, x: unknown, y: unknown, button: unknown) => {
    if (phase !== "down") return;
    if (typeof x !== "number" || typeof y !== "number" || typeof button !== "number") return;
    // Main reports presses inside a frame in that frame's coordinates.
    const inFrame = document.querySelector("iframe:hover, frame:hover, object:hover, embed:hover");
    if (inFrame) return;
    ipcRenderer.sendToHost(POINTER_DOWN_HOST_CHANNEL);
    ipcRenderer.send(HUMAN_INPUT_CHANNEL, { kind: "pointer", x, y, button });
  },
);
