// Sandboxed preload injected into every embedded browser <webview> guest (enforced in main.ts via
// will-attach-webview). Channel names are inlined because a sandboxed preload may require only
// electron; preview/guestPreload.test.ts verifies they match GuestProtocol.ts.
const { ipcRenderer } = require("electron") as typeof import("electron");

const HUMAN_INPUT_CHANNEL = "preview:human-input";
const POINTER_DOWN_HOST_CHANNEL = "preview:pointer-down";
const PAGE_UNHANDLED_SHORTCUT_CHANNEL = "preview:page-unhandled-shortcut";
const THUMB_PRESS_CHANNEL = "preview:thumb-press";
const RECORDING_CURSOR_CHANNEL = "preview:recording-cursor";
const RECORDING_INPUT_CHANNEL = "preview:recording-input";

const COMPOSITION_KEEPALIVE_MS = 250;

let isComposing = false;
let justEndedComposition = false;
let clearJustEndedTimer: ReturnType<typeof setTimeout> | null = null;
let lastCompositionSignalAt = 0;

const reportHumanCompositionInput = (force: boolean): void => {
  const now = Date.now();
  if (!force && now - lastCompositionSignalAt < COMPOSITION_KEEPALIVE_MS) return;
  lastCompositionSignalAt = now;
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, { kind: "composition" });
};

const clearJustEndedComposition = (): void => {
  justEndedComposition = false;
  if (clearJustEndedTimer !== null) {
    clearTimeout(clearJustEndedTimer);
    clearJustEndedTimer = null;
  }
};

const markJustEndedComposition = (): void => {
  justEndedComposition = true;
  if (clearJustEndedTimer !== null) clearTimeout(clearJustEndedTimer);
  clearJustEndedTimer = setTimeout(() => {
    justEndedComposition = false;
    clearJustEndedTimer = null;
  }, 0);
};

const isComposingKeyEvent = (event: KeyboardEvent): boolean =>
  event.isComposing ||
  isComposing ||
  justEndedComposition ||
  event.key === "Process" ||
  event.key === "Dead" ||
  event.keyCode === 229;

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
  if (!event.isTrusted || isComposingKeyEvent(event)) return;
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, {
    kind: "key",
    key: event.key,
    code: event.code,
  });
};

window.addEventListener(
  "compositionstart",
  (event) => {
    if (!event.isTrusted) return;
    isComposing = true;
    clearJustEndedComposition();
    reportHumanCompositionInput(true);
  },
  true,
);

window.addEventListener(
  "compositionupdate",
  (event) => {
    if (!event.isTrusted) return;
    isComposing = true;
    reportHumanCompositionInput(false);
  },
  true,
);

window.addEventListener(
  "compositionend",
  (event) => {
    if (!event.isTrusted) return;
    isComposing = false;
    markJustEndedComposition();
    reportHumanCompositionInput(true);
  },
  true,
);

window.addEventListener(
  "keyup",
  (event) => {
    if (!event.isTrusted) return;
    if (justEndedComposition) clearJustEndedComposition();
  },
  true,
);

window.addEventListener("blur", () => {
  isComposing = false;
  clearJustEndedComposition();
});

window.addEventListener("pointerdown", reportHumanPointerInput, true);
window.addEventListener("keydown", reportHumanKeyInput, true);

// Page-first shortcuts (find, zoom) reach the host app only when the page leaves them unhandled.
window.addEventListener(
  "keydown",
  (event) => {
    if (
      !event.isTrusted ||
      event.repeat ||
      isComposingKeyEvent(event) ||
      !(event.metaKey || event.ctrlKey || event.altKey || /^F\d{1,2}$/u.test(event.key))
    )
      return;
    // Let the guest handle the chord before deciding whether to forward it.
    setTimeout(() => {
      if (event.defaultPrevented || isComposing) return;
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

// Main intercepts mouse back/forward buttons so the host window never navigates; replay down presses
// as human input when not over an embedded frame.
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

// While main marks the tab as recording, stream trusted pointer events to the host compositor so it
// renders the cursor overlay without injecting DOM elements into the page. Pointer moves are coalesced
// to one message per animation frame in video pixels (CSS px * devicePixelRatio).
let recording = false;
let pendingMove: { readonly x: number; readonly y: number } | null = null;
let moveFrame = 0;
const sendMove = (): void => {
  moveFrame = 0;
  if (!recording || pendingMove === null) return;
  const scale = window.devicePixelRatio || 1;
  ipcRenderer.send(RECORDING_INPUT_CHANNEL, { type: "pointer-move", x: pendingMove.x * scale, y: pendingMove.y * scale });
  pendingMove = null;
};
window.addEventListener(
  "pointermove",
  (event) => {
    if (!recording || !event.isTrusted) return;
    pendingMove = { x: event.clientX, y: event.clientY };
    if (moveFrame === 0) moveFrame = requestAnimationFrame(sendMove);
  },
  true,
);
const reportRecordingPress = (phase: "down" | "up") => (event: PointerEvent) => {
  if (!recording || !event.isTrusted) return;
  const { innerWidth: width, innerHeight: height } = window;
  ipcRenderer.send(RECORDING_INPUT_CHANNEL, { type: "pointer", phase, x: event.clientX, y: event.clientY, width, height });
};
window.addEventListener("pointerdown", reportRecordingPress("down"), true);
window.addEventListener("pointerup", reportRecordingPress("up"), true);
window.addEventListener("pointercancel", reportRecordingPress("up"), true);
ipcRenderer.on(RECORDING_CURSOR_CHANNEL, (_event, active: unknown) => {
  recording = active === true;
  if (recording) return;
  pendingMove = null;
  if (moveFrame !== 0) cancelAnimationFrame(moveFrame);
  moveFrame = 0;
});
