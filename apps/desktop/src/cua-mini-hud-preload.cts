// Sandboxed preload for the floating Computer Use Mini-HUD window.
// Pattern lifted from apps/desktop/src/mac-permission-preload.cts (no page script, strict CSP).
const { ipcRenderer } = require("electron") as typeof import("electron");

const CUA_MINI_HUD_STATE_CHANNEL = "goat2:cua-mini-hud-state";
const CUA_MINI_HUD_ACTION_CHANNEL = "goat2:cua-mini-hud-action";

interface HudStatePayload {
  readonly visible: boolean;
  readonly phase: "acting" | "thinking" | "paused" | "needs_you";
  readonly targetKind: "desktop" | "browser";
  readonly targetLabel: string;
  readonly actionSummary: string;
  readonly startedAtMs: number;
  readonly pausedAtMs?: number;
  readonly activeCount: number;
  readonly canResume: boolean;
  readonly escAvailable?: boolean;
  readonly pendingAction?: "pausing" | "resuming" | "taking_over" | "stopping";
  readonly uiStrings?: { controls: string; elapsed: string; pauseAria: string; resumeAria: string; pause: string; resume: string; takeoverAria: string; takeover: string; stopAria: string; stop: string };
}

function isHudStatePayload(value: unknown): value is HudStatePayload {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const v = value as Record<string, unknown>;
  return (
    typeof v.visible === "boolean" &&
    (v.phase === "acting" || v.phase === "thinking" || v.phase === "paused" || v.phase === "needs_you") &&
    (v.targetKind === "desktop" || v.targetKind === "browser") &&
    typeof v.targetLabel === "string" &&
    typeof v.actionSummary === "string" &&
    typeof v.startedAtMs === "number" &&
    Number.isFinite(v.startedAtMs) &&
    typeof v.activeCount === "number" &&
    Number.isFinite(v.activeCount) &&
    typeof v.canResume === "boolean"
  );
}

function formatTimer(elapsedMs: number): string {
  const totalSeconds = Math.max(0, Math.floor(elapsedMs / 1000));
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  const paddedSeconds = String(seconds).padStart(2, "0");
  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${paddedSeconds}`;
  }
  return `${minutes}:${paddedSeconds}`;
}

let currentState: HudStatePayload | null = null;
let timerHandle: ReturnType<typeof setInterval> | null = null;

function stopTimer(): void {
  if (timerHandle !== null) {
    clearInterval(timerHandle);
    timerHandle = null;
  }
}

function updateTimerDisplay(): void {
  const timerEl = document.getElementById("timer");
  if (!timerEl || !currentState || !currentState.visible) return;
  const refNow =
    currentState.phase === "paused" && typeof currentState.pausedAtMs === "number"
      ? currentState.pausedAtMs
      : Date.now();
  timerEl.textContent = formatTimer(refNow - currentState.startedAtMs);
}

function renderState(state: HudStatePayload): void {
  currentState = state;
  const pill = document.getElementById("pill");
  const dot = document.getElementById("dot");
  const targetEl = document.getElementById("target");
  const sepEl = document.getElementById("sep");
  const summaryEl = document.getElementById("summary");
  const countEl = document.getElementById("count");
  const toggleBtn = document.getElementById("btn-toggle") as HTMLButtonElement | null;
  const toggleLabel = document.getElementById("btn-toggle-label");
  const iconPause = document.getElementById("icon-pause");
  const iconResume = document.getElementById("icon-resume");
  const takeOverBtn = document.getElementById("btn-takeover") as HTMLButtonElement | null;
  const stopBtn = document.getElementById("btn-stop") as HTMLButtonElement | null;
  const stopEsc = document.getElementById("stop-esc");
  const strings = state.uiStrings;
  if (strings && typeof strings === "object") {
    if (pill && typeof strings.controls === "string") pill.setAttribute("aria-label", strings.controls);
    const timer = document.getElementById("timer");
    if (timer && typeof strings.elapsed === "string") timer.setAttribute("aria-label", strings.elapsed);
    if (toggleBtn && typeof strings.pauseAria === "string" && typeof strings.resumeAria === "string") { toggleBtn.dataset.pauseLabel = strings.pauseAria; toggleBtn.dataset.resumeLabel = strings.resumeAria; }
    if (toggleLabel && typeof strings.pause === "string" && typeof strings.resume === "string") { toggleLabel.dataset.pauseLabel = strings.pause; toggleLabel.dataset.resumeLabel = strings.resume; }
    if (takeOverBtn && typeof strings.takeoverAria === "string") takeOverBtn.setAttribute("aria-label", strings.takeoverAria);
    if (takeOverBtn && typeof strings.takeover === "string") takeOverBtn.textContent = strings.takeover;
    if (stopBtn && typeof strings.stopAria === "string") stopBtn.setAttribute("aria-label", strings.stopAria);
    const stopLabel = document.getElementById("btn-stop-label");
    if (stopLabel && typeof strings.stop === "string") stopLabel.textContent = strings.stop;
  }

  if (pill) {
    pill.dataset.phase = state.phase;
    pill.dataset.targetKind = state.targetKind;
  }
  if (dot) {
    dot.dataset.phase = state.phase;
  }
  if (targetEl) {
    targetEl.textContent = state.targetLabel;
  }
  if (summaryEl) {
    summaryEl.textContent = state.actionSummary;
  }
  if (sepEl) {
    sepEl.hidden = state.targetLabel.length === 0 || state.actionSummary.length === 0;
  }
  if (countEl) {
    if (state.activeCount > 1) {
      countEl.textContent = `+${state.activeCount - 1}`;
      countEl.hidden = false;
    } else {
      countEl.textContent = "";
      countEl.hidden = true;
    }
  }

  const showResume = state.phase === "paused" || (state.phase === "needs_you" && state.canResume);
  const busy = state.pendingAction !== undefined;
  if (toggleBtn) {
    toggleBtn.dataset.action = showResume ? "resume" : "pause";
    toggleBtn.disabled = busy;
    toggleBtn.setAttribute("aria-label", showResume ? toggleBtn.dataset.resumeLabel ?? "" : toggleBtn.dataset.pauseLabel ?? "");
  }
  if (toggleLabel) {
    toggleLabel.textContent = showResume ? toggleLabel.dataset.resumeLabel ?? "" : toggleLabel.dataset.pauseLabel ?? "";
  }
  if (iconPause) iconPause.style.display = showResume ? "none" : "block";
  if (iconResume) iconResume.style.display = showResume ? "block" : "none";
  if (takeOverBtn) {
    takeOverBtn.disabled = busy;
  }
  if (stopBtn) {
    stopBtn.disabled = busy;
  }
  if (stopEsc) {
    stopEsc.hidden = state.escAvailable !== true;
  }

  updateTimerDisplay();
  stopTimer();
  if (state.visible && state.phase !== "paused") {
    timerHandle = setInterval(updateTimerDisplay, 1000);
  }
}

ipcRenderer.on(CUA_MINI_HUD_STATE_CHANNEL, (_event, payload: unknown) => {
  if (!isHudStatePayload(payload)) return;
  renderState(payload);
});

window.addEventListener("DOMContentLoaded", () => {
  const sendAction = (
    payload:
      | { readonly kind: "pause" | "resume" | "take-over" | "stop" }
      | { readonly kind: "drag-delta"; readonly dx: number; readonly dy: number },
  ) => {
    ipcRenderer.send(CUA_MINI_HUD_ACTION_CHANNEL, payload);
  };

  document.getElementById("btn-toggle")?.addEventListener("click", () => {
    const btn = document.getElementById("btn-toggle");
    const action = btn?.dataset.action === "resume" ? "resume" : "pause";
    sendAction({ kind: action });
  });
  document.getElementById("btn-takeover")?.addEventListener("click", () => {
    sendAction({ kind: "take-over" });
  });
  document.getElementById("btn-stop")?.addEventListener("click", () => {
    sendAction({ kind: "stop" });
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      sendAction({ kind: "stop" });
    }
  });

  // Pointer-based pill dragging keeps focusable:false intact and lets main clamp bounds to workArea.
  const pill = document.getElementById("pill");
  let dragging = false;
  let lastScreenX = 0;
  let lastScreenY = 0;
  pill?.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    const target = event.target as HTMLElement | null;
    if (target?.closest("button")) return;
    dragging = true;
    lastScreenX = event.screenX;
    lastScreenY = event.screenY;
    pill.dataset.dragging = "true";
    try {
      pill.setPointerCapture(event.pointerId);
    } catch {
      // Capture may fail on synthetic events.
    }
  });
  pill?.addEventListener("pointermove", (event) => {
    if (!dragging) return;
    const dx = Math.round(event.screenX - lastScreenX);
    const dy = Math.round(event.screenY - lastScreenY);
    if (dx === 0 && dy === 0) return;
    lastScreenX = event.screenX;
    lastScreenY = event.screenY;
    sendAction({ kind: "drag-delta", dx, dy });
  });
  const endDrag = (event: PointerEvent) => {
    if (!dragging) return;
    dragging = false;
    delete pill?.dataset.dragging;
    try {
      pill?.releasePointerCapture(event.pointerId);
    } catch {
      // Ignore if capture was already released.
    }
  };
  pill?.addEventListener("pointerup", endDrag);
  pill?.addEventListener("pointercancel", endDrag);

  if (currentState) renderState(currentState);
});

window.addEventListener("unload", () => {
  stopTimer();
});
