// Paired-person interactive live-view takeover overlay for expanded web/desktop cards (S5 parity).
// Enforces Privacy Rules 1-5: read-only default, explicit "Take control", unmistakable persistent
// "You are controlling" banner + one-click "Give back", contract-bounded input mapping, and
// immediate auto-release on give-back, collapse, unmount, hide, blur, disconnect, or host revoke.
import { useEffect, useRef, useState } from "react";
import type {
  LiveViewControlState,
  LiveViewInputEvent,
  LiveViewMouseButton,
  MachineRef,
  PreviewFrameSurface,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { threadKeyParts } from "../../../../host/threadIdentity.ts";
import { useWebT } from "../../../../i18n/index.ts";

const COORD_MAX = 16_384;
const WHEEL_MIN = -32_768;
const WHEEL_MAX = 32_768;
const KEY_TOKEN_MAX = 64;
const TEXT_MAX = 10_000;
const MOVE_THROTTLE_MS = 32;

function clampInt(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.min(max, Math.round(value)));
}

function sanitizeText(raw: string): string {
  const cleaned = raw.replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/g, "");
  if (!cleaned) return "";
  const chars = Array.from(cleaned);
  return chars.length <= TEXT_MAX ? cleaned : chars.slice(0, TEXT_MAX).join("");
}

function sanitizeKeyToken(raw: string): string {
  const cleaned = raw.replace(/[\u0000-\u001F\u007F-\u009F]/g, "");
  if (!cleaned) return "";
  const chars = Array.from(cleaned);
  return chars.length <= KEY_TOKEN_MAX ? cleaned : chars.slice(0, KEY_TOKEN_MAX).join("");
}

function eventModifiers(e: {
  readonly altKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly shiftKey: boolean;
}): number {
  return (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);
}

function mouseButtonFromCode(button: number): LiveViewMouseButton {
  if (button === 0) return "left";
  if (button === 1) return "middle";
  if (button === 2) return "right";
  return "none";
}

export interface LiveViewInteractiveBarProps {
  readonly client: HostClient | null;
  readonly threadId: string;
  readonly machine?: MachineRef | null | undefined;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string | undefined;
  readonly active: boolean;
  readonly disconnectEpoch: number;
  readonly viewportWidth: number;
  readonly viewportHeight: number;
  readonly onControlChange?: (controlling: boolean) => void;
}

export interface LiveViewControlHandle {
  readonly controlling: boolean;
  readonly anotherViewer: boolean;
  readonly pending: boolean;
  readonly error: string | null;
  readonly viewportWidth: number;
  readonly viewportHeight: number;
  readonly takeControl: () => void;
  readonly giveBack: () => void;
  readonly sendEvent: (event: LiveViewInputEvent) => void;
}

export function useWebLiveViewControl(props: LiveViewInteractiveBarProps): LiveViewControlHandle {
  const {
    client,
    threadId,
    machine,
    surface,
    tabId,
    active,
    disconnectEpoch,
    viewportWidth: frameViewportW,
    viewportHeight: frameViewportH,
    onControlChange,
  } = props;
  const [controller, setController] = useState<LiveViewControlState["controller"]>("none");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [serverViewport, setServerViewport] = useState<{ readonly w: number; readonly h: number } | null>(null);

  const controllerRef = useRef<LiveViewControlState["controller"]>("none");
  const activeRef = useRef(active);
  const mountedRef = useRef(true);
  const epochRef = useRef(0);
  const lastGenRef = useRef(0);
  const onControlChangeRef = useRef(onControlChange);

  controllerRef.current = controller;
  activeRef.current = active;
  onControlChangeRef.current = onControlChange;

  const rawThreadId = threadKeyParts(threadId)?.threadId ?? threadId;

  function applyController(next: LiveViewControlState["controller"]) {
    const prev = controllerRef.current;
    controllerRef.current = next;
    setController(next);
    if ((prev === "you") !== (next === "you")) {
      onControlChangeRef.current?.(next === "you");
    }
  }

  function releaseOnHost() {
    if (!client || typeof client.releaseLiveViewControl !== "function") return;
    void client
      .releaseLiveViewControl({
        threadId,
        ...(machine ? { machine } : {}),
        surface,
        ...(tabId !== undefined ? { tabId } : {}),
      })
      .catch(() => undefined);
  }

  function giveBack() {
    epochRef.current += 1;
    const wasControlling = controllerRef.current === "you";
    applyController("none");
    setError(null);
    if (!wasControlling) {
      setPending(false);
      return;
    }
    if (!client || typeof client.releaseLiveViewControl !== "function") {
      setPending(false);
      return;
    }
    setPending(true);
    void client
      .releaseLiveViewControl({
        threadId,
        ...(machine ? { machine } : {}),
        surface,
        ...(tabId !== undefined ? { tabId } : {}),
      })
      .finally(() => {
        if (mountedRef.current) setPending(false);
      });
  }

  function takeControl() {
    if (!activeRef.current || !client || typeof client.takeLiveViewControl !== "function") return;
    const epoch = ++epochRef.current;
    setPending(true);
    setError(null);
    void client
      .takeLiveViewControl({
        threadId,
        ...(machine ? { machine } : {}),
        surface,
        ...(tabId !== undefined ? { tabId } : {}),
      })
      .then((res) => {
        const stale = !mountedRef.current || epochRef.current !== epoch || !activeRef.current;
        const nextCtrl = res.ok ? res.value?.liveViewControl : undefined;
        if (stale) {
          if (nextCtrl?.controller === "you") releaseOnHost();
          return;
        }
        if (res.ok && nextCtrl) {
          if (nextCtrl.generation >= lastGenRef.current) {
            lastGenRef.current = nextCtrl.generation;
          }
          if (nextCtrl.viewportWidth && nextCtrl.viewportHeight) {
            setServerViewport({ w: nextCtrl.viewportWidth, h: nextCtrl.viewportHeight });
          }
          applyController(nextCtrl.controller);
          setError(null);
        } else {
          applyController("none");
          setError(res.error?.message ?? "Could not take control.");
        }
      })
      .catch(() => {
        if (mountedRef.current && epochRef.current === epoch) {
          applyController("none");
          setError("Could not take control.");
        }
      })
      .finally(() => {
        if (mountedRef.current && epochRef.current === epoch) {
          setPending(false);
        }
      });
  }

  function sendEvent(event: LiveViewInputEvent) {
    if (
      controllerRef.current !== "you" ||
      !activeRef.current ||
      !client ||
      typeof client.sendLiveViewInput !== "function"
    ) {
      return;
    }
    void client
      .sendLiveViewInput({
        threadId,
        ...(machine ? { machine } : {}),
        surface,
        ...(tabId !== undefined ? { tabId } : {}),
        event,
      })
      .then((res) => {
        if (!mountedRef.current) return;
        if (!res.ok && res.error?.reason === "not_in_control") {
          epochRef.current += 1;
          setPending(false);
          applyController("none");
        }
      })
      .catch(() => undefined);
  }

  // oxlint-disable-next-line goat/react-effect-budget -- listens to external host live_view_control_changed push frames, window blur, and Escape for Rule 4 auto-release
  useEffect(() => {
    mountedRef.current = true;
    lastGenRef.current = 0;
    setServerViewport(null);
    const onBlur = () => {
      if (controllerRef.current === "you") {
        epochRef.current += 1;
        applyController("none");
        setPending(false);
        releaseOnHost();
      }
    };
    const onEscape = (event: KeyboardEvent) => {
      if (
        controllerRef.current !== "you" ||
        event.key !== "Escape" ||
        event.isComposing ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey
      ) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      giveBack();
    };
    window.addEventListener("blur", onBlur);
    window.addEventListener("keydown", onEscape, true);
    const unsubscribe =
      client && typeof client.subscribeLiveViewControlChanged === "function"
        ? client.subscribeLiveViewControlChanged((state) => {
            if (state.threadId !== rawThreadId || state.surface !== surface) return;
            if (tabId && state.tabId && state.tabId !== tabId) return;
            if (state.generation < lastGenRef.current) return;
            lastGenRef.current = state.generation;
            if (state.viewportWidth && state.viewportHeight) {
              setServerViewport({ w: state.viewportWidth, h: state.viewportHeight });
            }
            if (state.controller !== "you") {
              epochRef.current += 1;
              setPending(false);
            }
            applyController(state.controller);
          })
        : () => {};
    return () => {
      mountedRef.current = false;
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("keydown", onEscape, true);
      unsubscribe();
      epochRef.current += 1;
      if (controllerRef.current === "you") {
        controllerRef.current = "none";
        releaseOnHost();
      }
    };
  }, [client, threadId, rawThreadId, machine, surface, tabId]);

  // oxlint-disable-next-line goat/react-effect-budget -- synchronizes Rule 4 release when card becomes inactive, hidden, collapsed, or WS disconnects
  useEffect(() => {
    if (active) return;
    epochRef.current += 1;
    setPending(false);
    setError(null);
    if (controllerRef.current === "you") {
      applyController("none");
      releaseOnHost();
    } else if (controllerRef.current !== "none") {
      applyController("none");
    }
  }, [active, disconnectEpoch]);

  return {
    controlling: active && controller === "you",
    anotherViewer: active && controller === "anotherViewer",
    pending,
    error,
    viewportWidth: serverViewport?.w ?? frameViewportW,
    viewportHeight: serverViewport?.h ?? frameViewportH,
    takeControl,
    giveBack,
    sendEvent,
  };
}

export function LiveViewInteractiveSurface({
  control,
  children,
}: {
  readonly control: LiveViewControlHandle;
  readonly children: React.ReactNode;
}) {
  const surfaceRef = useRef<HTMLDivElement>(null);
  const lastMoveAtRef = useRef(0);
  const lastClickRef = useRef<{ readonly at: number; readonly x: number; readonly y: number; readonly button: number; readonly count: number }>({
    at: 0,
    x: 0,
    y: 0,
    button: -1,
    count: 0,
  });

  function mapPoint(clientX: number, clientY: number): { readonly x: number; readonly y: number } {
    const rect = surfaceRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || rect.height <= 0) return { x: 0, y: 0 };
    const fx = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    const fy = Math.max(0, Math.min(1, (clientY - rect.top) / rect.height));
    return {
      x: clampInt(fx * control.viewportWidth, 0, COORD_MAX),
      y: clampInt(fy * control.viewportHeight, 0, COORD_MAX),
    };
  }

  return (
    <div
      ref={surfaceRef}
      tabIndex={control.controlling ? 0 : -1}
      data-live-view-interactive={control.controlling ? "true" : "false"}
      className={`relative size-full outline-none ${control.controlling ? "cursor-crosshair ring-2 ring-sky-500/80" : ""}`}
      onContextMenu={(event) => {
        if (control.controlling) event.preventDefault();
      }}
      onPointerDown={(event) => {
        if (!control.controlling) return;
        event.preventDefault();
        surfaceRef.current?.focus({ preventScroll: true });
        const pt = mapPoint(event.clientX, event.clientY);
        const now = Date.now();
        const prev = lastClickRef.current;
        const multiClick =
          prev.button === event.button &&
          now - prev.at <= 400 &&
          Math.abs(event.clientX - prev.x) <= 8 &&
          Math.abs(event.clientY - prev.y) <= 8;
        const clickCount = multiClick ? Math.min(3, prev.count + 1) : 1;
        lastClickRef.current = { at: now, x: event.clientX, y: event.clientY, button: event.button, count: clickCount };
        control.sendEvent({
          type: "mouse",
          action: "down",
          x: pt.x,
          y: pt.y,
          button: mouseButtonFromCode(event.button),
          buttons: clampInt(event.buttons, 0, 255) & 7,
          clickCount,
          modifiers: eventModifiers(event),
        });
      }}
      onPointerUp={(event) => {
        if (!control.controlling) return;
        event.preventDefault();
        const pt = mapPoint(event.clientX, event.clientY);
        const clickCount = lastClickRef.current.button === event.button ? Math.max(1, lastClickRef.current.count) : 1;
        control.sendEvent({
          type: "mouse",
          action: "up",
          x: pt.x,
          y: pt.y,
          button: mouseButtonFromCode(event.button),
          buttons: clampInt(event.buttons, 0, 255) & 7,
          clickCount,
          modifiers: eventModifiers(event),
        });
      }}
      onPointerMove={(event) => {
        if (!control.controlling || event.buttons === 0) return;
        const now = Date.now();
        if (now - lastMoveAtRef.current < MOVE_THROTTLE_MS) return;
        lastMoveAtRef.current = now;
        const pt = mapPoint(event.clientX, event.clientY);
        control.sendEvent({
          type: "mouse",
          action: "move",
          x: pt.x,
          y: pt.y,
          button: "none",
          buttons: clampInt(event.buttons, 0, 255) & 7,
          clickCount: 0,
          modifiers: eventModifiers(event),
        });
      }}
      onWheel={(event) => {
        if (!control.controlling) return;
        event.preventDefault();
        const pt = mapPoint(event.clientX, event.clientY);
        control.sendEvent({
          type: "wheel",
          x: pt.x,
          y: pt.y,
          deltaX: clampInt(event.deltaX, WHEEL_MIN, WHEEL_MAX),
          deltaY: clampInt(event.deltaY, WHEEL_MIN, WHEEL_MAX),
          modifiers: eventModifiers(event),
        });
      }}
      onKeyDown={(event) => {
        if (!control.controlling) return;
        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          control.giveBack();
          return;
        }
        event.preventDefault();
        event.stopPropagation();
        const key = sanitizeKeyToken(event.key);
        if (!key) return;
        const code = sanitizeKeyToken(event.code);
        control.sendEvent({
          type: "key",
          action: "down",
          key,
          code,
          ...(Number.isFinite(event.keyCode) ? { keyCode: clampInt(event.keyCode, 0, 65_535) } : {}),
          modifiers: eventModifiers(event),
        });
      }}
      onKeyUp={(event) => {
        if (!control.controlling) return;
        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
        event.preventDefault();
        event.stopPropagation();
        const key = sanitizeKeyToken(event.key);
        if (!key) return;
        const code = sanitizeKeyToken(event.code);
        control.sendEvent({
          type: "key",
          action: "up",
          key,
          code,
          ...(Number.isFinite(event.keyCode) ? { keyCode: clampInt(event.keyCode, 0, 65_535) } : {}),
          modifiers: eventModifiers(event),
        });
      }}
      onCompositionEnd={(event) => {
        if (!control.controlling) return;
        const text = sanitizeText(event.data);
        if (!text) return;
        control.sendEvent({ type: "text", text });
      }}
      onPaste={(event) => {
        if (!control.controlling) return;
        event.preventDefault();
        const text = sanitizeText(event.clipboardData.getData("text/plain"));
        if (!text) return;
        control.sendEvent({ type: "text", text });
      }}
    >
      {children}
    </div>
  );
}

export function LiveViewControlBar({
  control,
  canOperate,
}: {
  readonly control: LiveViewControlHandle;
  readonly canOperate: boolean;
}) {
  const t = useWebT();
  if (!canOperate) return null;
  return (
    <div
      data-live-view-control-bar="true"
      className={`mr-8 flex items-center justify-between gap-2 rounded-lg border px-2.5 py-1 text-xs ${
        control.controlling
          ? "border-sky-500/40 bg-sky-500/10 text-sky-700 dark:text-sky-300"
          : "border-border bg-muted/50 text-muted-foreground"
      }`}
    >
      <span
        data-live-view-controlling={control.controlling ? "true" : "false"}
        className="truncate font-medium"
      >
        {control.controlling
          ? t("previewSessions.youAreControlling")
          : control.anotherViewer
            ? t("previewSessions.anotherViewerControlling")
            : control.error ?? t("previewSessions.watchingLive")}
      </span>
      {control.controlling ? (
        <button
          type="button"
          data-live-view-give-back="true"
          disabled={control.pending}
          onClick={control.giveBack}
          className="shrink-0 rounded-md border border-border bg-background px-2.5 py-1 font-medium text-foreground text-xs hover:bg-muted disabled:opacity-50"
        >
          {t("previewSessions.giveBack")}
        </button>
      ) : (
        <button
          type="button"
          data-live-view-take-control="true"
          disabled={control.pending || control.anotherViewer}
          onClick={control.takeControl}
          className="shrink-0 rounded-md border border-border bg-background px-2.5 py-1 font-medium text-foreground text-xs hover:bg-muted disabled:opacity-50"
        >
          {t("previewSessions.takeControl")}
        </button>
      )}
    </div>
  );
}
