// Sandboxed preload injected into every embedded browser <webview> guest (enforced in main.ts via
// will-attach-webview). Channel names are inlined because a sandboxed preload may require only
// electron; preview/guestPreload.test.ts verifies they match GuestProtocol.ts.
const { contextBridge, ipcRenderer, webFrame } = require("electron") as typeof import("electron");

const HUMAN_INPUT_CHANNEL = "preview:human-input";
const POINTER_DOWN_HOST_CHANNEL = "preview:pointer-down";
const FIRST_PAINT_CHANNEL = "preview:first-paint";
const REQUEST_PAINT_CHANNEL = "preview:request-paint";
const PAGE_UNHANDLED_SHORTCUT_CHANNEL = "preview:page-unhandled-shortcut";
const THUMB_PRESS_CHANNEL = "preview:thumb-press";
const RECORDING_CURSOR_CHANNEL = "preview:recording-cursor";
const RECORDING_INPUT_CHANNEL = "preview:recording-input";
const START_PICK_CHANNEL = "preview:start-pick";
const CANCEL_PICK_CHANNEL = "preview:cancel-pick";
const ELEMENT_PICKED_CHANNEL = "preview:element-picked";
const ANNOTATION_CAPTURED_CHANNEL = "preview:annotation-captured";
const ANNOTATION_THEME_CHANNEL = "preview:annotation-theme";
const ANNOTATION_SEND_ENABLED_CHANNEL = "preview:annotation-send-enabled";
const PREVIEW_SYNC_PROMPT_CHANNEL = "preview:sync-prompt";

// Restore synchronous window.prompt() in guest <webview> (Electron overwrites it to throw).
const installSyncPromptBridge = (): void => {
  if (typeof contextBridge?.exposeInMainWorld !== "function" || typeof ipcRenderer?.sendSync !== "function") return;
  const promptBridge = (message?: unknown, defaultText?: unknown): string | null => {
    const res: unknown = ipcRenderer.sendSync(PREVIEW_SYNC_PROMPT_CHANNEL, {
      message: message === undefined ? "" : String(message),
      defaultPromptText: defaultText === undefined ? "" : String(defaultText),
    });
    return typeof res === "string" ? res : null;
  };
  const expose = (): void => {
    try {
      contextBridge.exposeInMainWorld("prompt", promptBridge);
    } catch {
      // Ignore if contextIsolation is disabled or prompt cannot be bound.
    }
  };
  if (typeof webFrame?.executeJavaScript === "function") {
    try {
      const deleted = webFrame.executeJavaScript("try { delete window.prompt; } catch {}");
      try {
        contextBridge.exposeInMainWorld("prompt", promptBridge);
        return;
      } catch {
        // Retry once executeJavaScript completes if delete ran asynchronously.
      }
      if (deleted && typeof (deleted as Promise<unknown>).then === "function") {
        void (deleted as Promise<unknown>).then(expose, expose);
      }
      return;
    } catch {
      // Fall through to direct expose.
    }
  }
  expose();
};
installSyncPromptBridge();

const COMPOSITION_KEEPALIVE_MS = 250;
const WHEEL_KEEPALIVE_MS = 150;

// Paint Timing is buffered per document, including when preload attaches after a paint.
// Isolated preload IPC lets the main process identify the sending frame.
let paintRequest: number | undefined;
const reportPaint = (entry: PerformanceEntry): void => {
  if (entry.name !== "first-paint" && entry.name !== "first-contentful-paint") return;
  if (paintRequest !== undefined) ipcRenderer.send(FIRST_PAINT_CHANNEL, { name: entry.name, request: paintRequest });
};
ipcRenderer.on(REQUEST_PAINT_CHANNEL, (_event, request: unknown) => {
  if (typeof request !== "number" || !Number.isSafeInteger(request)) return;
  paintRequest = request;
  for (const entry of performance.getEntriesByType("paint")) reportPaint(entry);
});
if (typeof PerformanceObserver !== "undefined" && PerformanceObserver.supportedEntryTypes?.includes("paint")) {
  const paintObserver = new PerformanceObserver((entries) => {
    for (const entry of entries.getEntries()) reportPaint(entry);
  });
  paintObserver.observe({ type: "paint", buffered: true });
}

let isComposing = false;
let justEndedComposition = false;
let clearJustEndedTimer: ReturnType<typeof setTimeout> | null = null;
let lastCompositionSignalAt = 0;
let lastWheelSignalAt = 0;

const reportHumanCompositionInput = (force: boolean): void => {
  const now = Date.now();
  if (!force && now - lastCompositionSignalAt < COMPOSITION_KEEPALIVE_MS) return;
  lastCompositionSignalAt = now;
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, { kind: "composition", sentAt: now });
};

const reportHumanWheelInput = (event: WheelEvent): void => {
  if (!event.isTrusted) return;
  const now = Date.now();
  if (now - lastWheelSignalAt < WHEEL_KEEPALIVE_MS) return;
  lastWheelSignalAt = now;
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, {
    kind: "wheel",
    x: event.clientX,
    y: event.clientY,
    sentAt: now,
  });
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
    // When this page saw the press: main judges agent echoes by it, not by when its busy loop got the message.
    sentAt: Date.now(),
  });
};

const reportHumanKeyInput = (event: KeyboardEvent): void => {
  if (!event.isTrusted || isComposingKeyEvent(event)) return;
  ipcRenderer.send(HUMAN_INPUT_CHANNEL, {
    kind: "key",
    key: event.key,
    code: event.code,
    sentAt: Date.now(),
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
window.addEventListener("wheel", reportHumanWheelInput, { capture: true, passive: true });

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
    ipcRenderer.send(HUMAN_INPUT_CHANNEL, { kind: "pointer", x, y, button, sentAt: Date.now() });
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

// Browser Element Picker & Page Annotation overlay (S2-15): isolated Shadow-DOM overlay so page CSS
// cannot distort it and cancellation leaves zero DOM artifacts.
const MAX_GUEST_HTML_CHARS = 4000;
const SENSITIVE_FIELD_RE =
  /(?:pass(?:word|wd|phrase)?|secret|token|api[_-]?key|auth|credential|ssn|credit|card|cvv|cvc|otp|pin|cc-(?:number|csc|exp)|비밀\s*번호|인증\s*번호|주민\s*(?:등록\s*)?번호|카드\s*번호|계좌\s*번호|보안\s*카드|보안\s*문자|보안\s*코드|간편\s*비밀\s*번호|결제\s*비밀\s*번호|유효\s*기간|생년\s*월일|암호|패스워드|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード)/iu;
const NON_SENSITIVE_GUEST_INPUT_TYPES = new Set([
  "checkbox",
  "radio",
  "button",
  "submit",
  "reset",
  "image",
  "range",
  "color",
  "file",
]);
const KEY_STYLE_PROPS = [
  "display",
  "position",
  "width",
  "height",
  "color",
  "background-color",
  "font-family",
  "font-size",
  "font-weight",
  "line-height",
  "padding",
  "margin",
  "border",
  "border-radius",
  "gap",
  "flex-direction",
  "z-index",
  "opacity",
] as const;

let pickActive = false;
let pickTheme: "light" | "dark" = "light";
let pickSendEnabled = false;
let overlayHost: HTMLDivElement | null = null;
let highlightBox: HTMLDivElement | null = null;
let badgeBox: HTMLDivElement | null = null;
let popoverBox: HTMLDivElement | null = null;
let popoverLabel: HTMLDivElement | null = null;
let popoverTextarea: HTMLTextAreaElement | null = null;
let popoverSendBtn: HTMLButtonElement | null = null;
let selectedElement: Element | null = null;
let selectedRect: { readonly x: number; readonly y: number; readonly width: number; readonly height: number } | null =
  null;

const isSensitiveGuestInput = (el: Element): boolean => {
  const tag = el.tagName.toLowerCase();
  if (tag !== "input" && tag !== "textarea") return false;
  const type = (el.getAttribute("type") ?? "").toLowerCase();
  if (type === "password" || type === "hidden") return true;
  if (tag === "input" && NON_SENSITIVE_GUEST_INPUT_TYPES.has(type)) return false;
  const check = [
    el.getAttribute("name") ?? "",
    el.getAttribute("id") ?? "",
    el.getAttribute("autocomplete") ?? "",
    el.getAttribute("aria-label") ?? "",
    el.getAttribute("placeholder") ?? "",
    el.getAttribute("title") ?? "",
  ].join(" ");
  return SENSITIVE_FIELD_RE.test(check);
};

const scrubElementClone = (root: Element): void => {
  const nodes: Element[] = [root];
  if (typeof root.querySelectorAll === "function") {
    for (const child of Array.from(root.querySelectorAll("input, textarea"))) {
      nodes.push(child);
    }
  }
  for (const node of nodes) {
    if (!isSensitiveGuestInput(node)) continue;
    if (node.hasAttribute("value")) node.setAttribute("value", "[REDACTED]");
    if (node.tagName.toLowerCase() === "textarea") node.textContent = "[REDACTED]";
  }
};

const buildGuestHtmlPreview = (el: Element): string => {
  let raw = "";
  if (typeof el.cloneNode === "function") {
    const cloned = el.cloneNode(true) as Element;
    scrubElementClone(cloned);
    raw = typeof cloned.outerHTML === "string" ? cloned.outerHTML : "";
  } else {
    raw = typeof el.outerHTML === "string" ? el.outerHTML : "";
  }
  if (raw.length > MAX_GUEST_HTML_CHARS) {
    return `${raw.slice(0, MAX_GUEST_HTML_CHARS - 1)}…`;
  }
  return raw;
};

const buildGuestSelector = (el: Element): string => {
  const tag = el.tagName.toLowerCase();
  const id = el.getAttribute("id")?.trim();
  if (id && /^[A-Za-z_][A-Za-z0-9_-]*$/u.test(id)) return `#${id}`;
  const testId = el.getAttribute("data-testid")?.trim();
  if (testId && /^[A-Za-z0-9_.:-]+$/u.test(testId)) return `${tag}[data-testid="${testId}"]`;
  const parts: string[] = [];
  let cursor: Element | null = el;
  for (let depth = 0; cursor && depth < 4; depth++) {
    const name = cursor.tagName.toLowerCase();
    const curId = cursor.getAttribute("id")?.trim();
    if (curId && /^[A-Za-z_][A-Za-z0-9_-]*$/u.test(curId)) {
      parts.unshift(`#${curId}`);
      break;
    }
    const cls = (cursor.getAttribute("class") ?? "")
      .trim()
      .split(/\s+/u)
      .filter((token) => /^[A-Za-z_-][A-Za-z0-9_-]*$/u.test(token))
      .slice(0, 2)
      .map((token) => `.${token}`)
      .join("");
    parts.unshift(`${name}${cls}`);
    cursor = cursor.parentElement;
    if (!cursor || cursor.tagName.toLowerCase() === "body" || cursor.tagName.toLowerCase() === "html") break;
  }
  return parts.join(" > ") || tag;
};

const extractGuestStyles = (el: Element): string => {
  if (typeof window.getComputedStyle !== "function") return "";
  try {
    const computed = window.getComputedStyle(el);
    const lines: string[] = [];
    for (const prop of KEY_STYLE_PROPS) {
      const value = computed.getPropertyValue(prop)?.trim();
      if (!value || value === "none" || value === "normal" || value === "auto" || value === "0px") continue;
      lines.push(`${prop}: ${value};`);
    }
    return lines.join("\n");
  } catch {
    return "";
  }
};

const measureElementRect = (
  el: Element,
): { readonly x: number; readonly y: number; readonly width: number; readonly height: number } => {
  if (typeof el.getBoundingClientRect !== "function") return { x: 0, y: 0, width: 0, height: 0 };
  const rect = el.getBoundingClientRect();
  return {
    x: Math.round(rect.left),
    y: Math.round(rect.top),
    width: Math.max(0, Math.round(rect.width)),
    height: Math.max(0, Math.round(rect.height)),
  };
};

const buildPickedElementPayload = (el: Element) => ({
  pageUrl: typeof window.location?.href === "string" ? window.location.href : "",
  pageTitle: typeof document.title === "string" && document.title.trim().length > 0 ? document.title.trim() : null,
  tagName: el.tagName.toLowerCase(),
  selector: buildGuestSelector(el),
  htmlPreview: buildGuestHtmlPreview(el),
  componentName: null,
  source: null,
  stack: [],
  styles: extractGuestStyles(el),
  pickedAt: typeof Date === "function" ? new Date(Date.now()).toISOString() : new globalThis.Date().toISOString(),
});

const isEventInsideOverlay = (event: Event): boolean => {
  if (!overlayHost) return false;
  if (event.target === overlayHost) return true;
  if (typeof event.composedPath === "function") {
    return event.composedPath().includes(overlayHost);
  }
  return false;
};

const updateHighlight = (el: Element | null): void => {
  if (!highlightBox || !badgeBox) return;
  if (!el) {
    highlightBox.style.display = "none";
    badgeBox.style.display = "none";
    return;
  }
  const rect = measureElementRect(el);
  highlightBox.style.display = "block";
  highlightBox.style.left = `${rect.x}px`;
  highlightBox.style.top = `${rect.y}px`;
  highlightBox.style.width = `${rect.width}px`;
  highlightBox.style.height = `${rect.height}px`;
  const selector = buildGuestSelector(el);
  badgeBox.textContent = `${selector} · ${rect.width}×${rect.height}`;
  badgeBox.style.display = "block";
  const badgeTop = rect.y >= 28 ? rect.y - 26 : Math.min(window.innerHeight - 28, rect.y + rect.height + 6);
  badgeBox.style.left = `${Math.max(6, Math.min(window.innerWidth - 220, rect.x))}px`;
  badgeBox.style.top = `${Math.max(6, badgeTop)}px`;
};

const unmountPickerOverlay = (): void => {
  pickActive = false;
  selectedElement = null;
  selectedRect = null;
  if (overlayHost) {
    overlayHost.remove();
    overlayHost = null;
  }
  highlightBox = null;
  badgeBox = null;
  popoverBox = null;
  popoverLabel = null;
  popoverTextarea = null;
  popoverSendBtn = null;
};

const submitPickedAnnotation = (submission: "attach" | "send"): void => {
  const target = selectedElement;
  if (!target) {
    unmountPickerOverlay();
    return;
  }
  const rect = selectedRect ?? measureElementRect(target);
  const element = buildPickedElementPayload(target);
  const comment = popoverTextarea?.value.trim() ?? "";
  // Unmount overlay before notifying main so main's capturePage sees the clean page.
  unmountPickerOverlay();
  if (comment.length === 0 && submission === "attach") {
    ipcRenderer.send(ELEMENT_PICKED_CHANNEL, { element, rect, comment: "", submission });
    return;
  }
  ipcRenderer.send(ANNOTATION_CAPTURED_CHANNEL, { element, rect, comment, submission });
};

const showAnnotationPopover = (el: Element): void => {
  selectedElement = el;
  selectedRect = measureElementRect(el);
  updateHighlight(el);
  if (!popoverBox || !popoverLabel || !popoverTextarea) {
    submitPickedAnnotation("attach");
    return;
  }
  popoverLabel.textContent = `${buildGuestSelector(el)} · ${selectedRect.width}×${selectedRect.height}`;
  popoverTextarea.value = "";
  if (popoverSendBtn) popoverSendBtn.style.display = pickSendEnabled ? "inline-flex" : "none";
  popoverBox.style.display = "flex";
  const popWidth = 280;
  const popHeight = 132;
  const left = Math.max(8, Math.min(window.innerWidth - popWidth - 8, selectedRect.x));
  const below = selectedRect.y + selectedRect.height + 10;
  const top =
    below + popHeight <= window.innerHeight - 8
      ? below
      : Math.max(8, selectedRect.y - popHeight - 10);
  popoverBox.style.left = `${left}px`;
  popoverBox.style.top = `${top}px`;
  popoverTextarea.focus();
};

const resolveHoverTarget = (event: PointerEvent | MouseEvent): Element | null => {
  let candidate: Element | null = null;
  if (typeof document.elementFromPoint === "function") {
    candidate = document.elementFromPoint(event.clientX, event.clientY);
  }
  if (!candidate && event.target instanceof Element) {
    candidate = event.target;
  }
  if (!candidate || candidate === overlayHost || candidate === document.documentElement) return null;
  return candidate;
};

const onPickPointerMove = (event: PointerEvent): void => {
  if (!pickActive || !event.isTrusted || selectedElement !== null) return;
  if (isEventInsideOverlay(event)) return;
  updateHighlight(resolveHoverTarget(event));
};

const onPickPointerBlock = (event: Event): void => {
  if (!pickActive || !event.isTrusted || isEventInsideOverlay(event)) return;
  event.preventDefault();
  event.stopImmediatePropagation?.();
  event.stopPropagation();
};

const onPickClick = (event: MouseEvent): void => {
  if (!pickActive || !event.isTrusted || isEventInsideOverlay(event)) return;
  event.preventDefault();
  event.stopImmediatePropagation?.();
  event.stopPropagation();
  if (selectedElement !== null) return;
  const target = resolveHoverTarget(event);
  if (!target) return;
  showAnnotationPopover(target);
};

const onPickKeyDown = (event: KeyboardEvent): void => {
  if (!pickActive || !event.isTrusted) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopImmediatePropagation?.();
    event.stopPropagation();
    unmountPickerOverlay();
    ipcRenderer.send(CANCEL_PICK_CHANNEL);
    return;
  }
  if (!isEventInsideOverlay(event)) {
    event.preventDefault();
    event.stopImmediatePropagation?.();
    event.stopPropagation();
  }
};

// Register capture-phase listeners at preload init (before any page script) so the picker intercepts
// clicks and Escape before page handlers while active.
window.addEventListener("pointermove", onPickPointerMove, true);
window.addEventListener("pointerdown", onPickPointerBlock, true);
window.addEventListener("mousedown", onPickPointerBlock, true);
window.addEventListener("click", onPickClick, true);
window.addEventListener("keydown", onPickKeyDown, true);

const mountPickerOverlay = (): void => {
  unmountPickerOverlay();
  pickActive = true;
  if (typeof document.createElement === "function" && document.documentElement) {
    const host = document.createElement("div");
    host.setAttribute("data-goat-preview-picker", "");
    host.setAttribute("data-theme", pickTheme);
    host.style.cssText =
      "all:initial;position:fixed;inset:0;pointer-events:none;z-index:2147483647;";
    if (typeof host.attachShadow === "function") {
      const shadow = host.attachShadow({ mode: "closed" });
      const style = document.createElement("style");
      style.textContent = [
        ":host{--bg:#ffffff;--fg:#111827;--muted:#6b7280;--border:rgba(17,24,39,.14);--accent:#2563eb;--accent-soft:rgba(37,99,235,.14);--shadow:0 10px 28px rgba(0,0,0,.18);}",
        ':host([data-theme="dark"]){--bg:#18181b;--fg:#f4f4f5;--muted:#a1a1aa;--border:rgba(255,255,255,.16);--accent:#60a5fa;--accent-soft:rgba(96,165,250,.18);--shadow:0 12px 32px rgba(0,0,0,.5);}',
        ".hl{position:fixed;display:none;pointer-events:none;box-sizing:border-box;border:2px solid var(--accent);background:var(--accent-soft);border-radius:4px;}",
        ".badge{position:fixed;display:none;pointer-events:none;max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;padding:2px 7px;border-radius:5px;font:600 12px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--accent);color:#fff;box-shadow:0 2px 8px rgba(0,0,0,.22);}",
        ".pop{position:fixed;display:none;flex-direction:column;gap:8px;width:280px;padding:10px;border-radius:10px;pointer-events:auto;box-sizing:border-box;background:var(--bg);color:var(--fg);border:1px solid var(--border);box-shadow:var(--shadow);font:12px/1.4 -apple-system,BlinkMacSystemFont,Segoe UI,sans-serif;}",
        ".pop-lbl{font:600 12px/1.3 ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--muted);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}",
        ".pop-in{width:100%;min-height:48px;resize:none;box-sizing:border-box;padding:6px 8px;border-radius:6px;border:1px solid var(--border);background:transparent;color:var(--fg);font:12px/1.4 inherit;outline:none;}",
        ".pop-in:focus{border-color:var(--accent);}",
        ".pop-row{display:flex;justify-content:flex-end;gap:6px;}",
        ".btn{display:inline-flex;align-items:center;justify-content:center;padding:4px 10px;border-radius:6px;border:1px solid var(--border);background:transparent;color:var(--fg);font:500 12px/1.4 inherit;cursor:pointer;}",
        ".btn-pri{background:var(--accent);border-color:var(--accent);color:#fff;}",
      ].join("");

      const hl = document.createElement("div");
      hl.className = "hl";
      const badge = document.createElement("div");
      badge.className = "badge";
      const pop = document.createElement("div");
      pop.className = "pop";
      const stopBubble = (event: Event): void => {
        event.stopPropagation();
      };
      pop.addEventListener("keydown", stopBubble);
      pop.addEventListener("keyup", stopBubble);
      pop.addEventListener("keypress", stopBubble);
      const lbl = document.createElement("div");
      lbl.className = "pop-lbl";
      const textarea = document.createElement("textarea");
      textarea.className = "pop-in";
      textarea.placeholder = "Add a note about this element (optional)…";
      textarea.addEventListener("keydown", (event) => {
        if (!event.isTrusted) return;
        event.stopPropagation();
        // A sandboxed preload cannot import the web IME helper (ui-state/ime), so this handler reads the event's own
        // isComposing flag, which the ime-enter-guard-missing ratchet checks for; isComposingKeyEvent adds the page's
        // compositionstart..compositionend window, keyCode 229 and Process/Dead keys.
        if (event.isComposing || isComposingKeyEvent(event)) return;
        if (event.key === "Escape") {
          event.preventDefault();
          unmountPickerOverlay();
          ipcRenderer.send(CANCEL_PICK_CHANNEL);
          return;
        }
        if (event.key === "Enter" && !event.shiftKey) {
          event.preventDefault();
          submitPickedAnnotation(pickSendEnabled && (event.metaKey || event.ctrlKey) ? "send" : "attach");
        }
      });

      const row = document.createElement("div");
      row.className = "pop-row";
      const cancelBtn = document.createElement("button");
      cancelBtn.type = "button";
      cancelBtn.className = "btn";
      cancelBtn.textContent = "Cancel";
      cancelBtn.addEventListener("click", (event) => {
        if (!event.isTrusted) return;
        event.preventDefault();
        event.stopPropagation();
        unmountPickerOverlay();
        ipcRenderer.send(CANCEL_PICK_CHANNEL);
      });
      const attachBtn = document.createElement("button");
      attachBtn.type = "button";
      attachBtn.className = "btn btn-pri";
      attachBtn.textContent = "Attach";
      attachBtn.addEventListener("click", (event) => {
        if (!event.isTrusted) return;
        event.preventDefault();
        event.stopPropagation();
        submitPickedAnnotation("attach");
      });
      const sendBtn = document.createElement("button");
      sendBtn.type = "button";
      sendBtn.className = "btn";
      sendBtn.textContent = "Send";
      sendBtn.style.display = pickSendEnabled ? "inline-flex" : "none";
      sendBtn.addEventListener("click", (event) => {
        if (!event.isTrusted) return;
        event.preventDefault();
        event.stopPropagation();
        submitPickedAnnotation("send");
      });
      row.append(cancelBtn, sendBtn, attachBtn);
      pop.append(lbl, textarea, row);
      shadow.append(style, hl, badge, pop);

      overlayHost = host;
      highlightBox = hl;
      badgeBox = badge;
      popoverBox = pop;
      popoverLabel = lbl;
      popoverTextarea = textarea;
      popoverSendBtn = sendBtn;
      document.documentElement.append(host);
    }
  }
};

ipcRenderer.on(START_PICK_CHANNEL, (_event, options: unknown) => {
  if (typeof options === "object" && options !== null) {
    const record = options as Record<string, unknown>;
    if (record["theme"] === "dark" || record["theme"] === "light") pickTheme = record["theme"];
    if (typeof record["sendEnabled"] === "boolean") pickSendEnabled = record["sendEnabled"];
  }
  mountPickerOverlay();
});

ipcRenderer.on(CANCEL_PICK_CHANNEL, () => {
  unmountPickerOverlay();
});

ipcRenderer.on(ANNOTATION_THEME_CHANNEL, (_event, theme: unknown) => {
  if (theme !== "light" && theme !== "dark") return;
  pickTheme = theme;
  if (overlayHost) overlayHost.setAttribute("data-theme", theme);
});

ipcRenderer.on(ANNOTATION_SEND_ENABLED_CHANNEL, (_event, enabled: unknown) => {
  if (typeof enabled !== "boolean") return;
  pickSendEnabled = enabled;
  if (popoverSendBtn) popoverSendBtn.style.display = enabled ? "inline-flex" : "none";
});
