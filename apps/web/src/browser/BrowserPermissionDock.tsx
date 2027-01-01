// Quiet non-modal browser permissions dock for Electron preview webviews (B-P0-1).
// Uses a ref-counted external store + useSyncExternalStore (0 useEffect hooks) so subscribing to
// previewBridge.permissions.onRequest signals dock readiness to Electron main at app lifetime.
import { useState, useSyncExternalStore } from "react";
import { CameraIcon, ExternalLinkIcon, ShieldIcon, XIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button";
import { toastManager } from "../components/ui/toast";
import {
  previewBridge,
  type Goat2PreviewPermissionDecision,
  type Goat2PreviewPermissionRequest,
  type Goat2PreviewPermissionResponseDecision,
  type Goat2PreviewPermissionsBridge,
} from "../components/preview/previewBridge";
import { useWebT, type WebTranslationKey } from "../i18n/index";

const EMPTY_PENDING: ReadonlyArray<Goat2PreviewPermissionRequest> = [];

interface PermissionsStore {
  readonly listeners: Set<() => void>;
  pending: ReadonlyArray<Goat2PreviewPermissionRequest>;
  settledIds: Set<string>;
  activeBridge: Goat2PreviewPermissionsBridge | null;
  offRequest: (() => void) | null;
  offSettled: (() => void) | null;
  generation: number;
}

const store: PermissionsStore = {
  listeners: new Set(),
  pending: EMPTY_PENDING,
  settledIds: new Set(),
  activeBridge: null,
  offRequest: null,
  offSettled: null,
  generation: 0,
};

function notify(): void {
  for (const listener of store.listeners) listener();
}

function upsertPending(request: Goat2PreviewPermissionRequest): void {
  if (store.settledIds.has(request.requestId)) return;
  const idx = store.pending.findIndex((item) => item.requestId === request.requestId);
  if (idx >= 0) {
    const next = [...store.pending];
    next[idx] = request;
    store.pending = next;
  } else {
    store.pending = [...store.pending, request];
  }
  notify();
}

function removePending(requestId: string): void {
  store.settledIds.add(requestId);
  if (store.settledIds.size > 256) {
    const oldest = store.settledIds.values().next().value;
    if (oldest !== undefined) store.settledIds.delete(oldest);
  }
  const next = store.pending.filter((item) => item.requestId !== requestId);
  if (next.length === store.pending.length) return;
  store.pending = next.length > 0 ? next : EMPTY_PENDING;
  notify();
}

function detachBridge(): void {
  store.generation += 1;
  store.offRequest?.();
  store.offSettled?.();
  store.offRequest = null;
  store.offSettled = null;
  store.activeBridge = null;
}

function attachBridge(bridge: Goat2PreviewPermissionsBridge | null): void {
  if (store.activeBridge === bridge) return;
  detachBridge();
  if (!bridge) {
    if (store.pending.length > 0) {
      store.pending = EMPTY_PENDING;
      notify();
    }
    return;
  }
  store.activeBridge = bridge;
  const gen = ++store.generation;
  store.offRequest = bridge.onRequest((request) => {
    if (store.generation !== gen) return;
    upsertPending(request);
  });
  store.offSettled = bridge.onSettled((event) => {
    if (store.generation !== gen) return;
    removePending(event.requestId);
  });
  void Promise.resolve(bridge.listPending()).then(
    (items) => {
      if (store.generation !== gen || !Array.isArray(items)) return;
      for (const item of items) upsertPending(item);
    },
    () => undefined,
  );
}

function resolveDefaultPermissionsBridge(): Goat2PreviewPermissionsBridge | null {
  return previewBridge?.permissions ?? null;
}

const NOOP_SUBSCRIBE = () => () => undefined;
const subscribeCache = new WeakMap<Goat2PreviewPermissionsBridge, (listener: () => void) => () => void>();

function subscribeForPermissionsBridge(
  bridge: Goat2PreviewPermissionsBridge | null,
): (listener: () => void) => () => void {
  if (!bridge) return NOOP_SUBSCRIBE;
  let fn = subscribeCache.get(bridge);
  if (!fn) {
    fn = (listener) => {
      store.listeners.add(listener);
      attachBridge(bridge);
      return () => {
        store.listeners.delete(listener);
        if (store.listeners.size === 0) {
          detachBridge();
        }
      };
    };
    subscribeCache.set(bridge, fn);
  }
  return fn;
}

function getPermissionsSnapshot(): ReadonlyArray<Goat2PreviewPermissionRequest> {
  return store.pending;
}

function getEmptyPermissionsSnapshot(): ReadonlyArray<Goat2PreviewPermissionRequest> {
  return EMPTY_PENDING;
}

function usePendingBrowserPermissions(
  explicitBridge?: Goat2PreviewPermissionsBridge | null,
): ReadonlyArray<Goat2PreviewPermissionRequest> {
  const bridge = explicitBridge !== undefined ? explicitBridge : resolveDefaultPermissionsBridge();
  return useSyncExternalStore(
    subscribeForPermissionsBridge(bridge),
    getPermissionsSnapshot,
    getEmptyPermissionsSnapshot,
  );
}

/** Reset module-level permissions store between unit tests. */
export function resetBrowserPermissionsStoreForTests(): void {
  detachBridge();
  store.pending = EMPTY_PENDING;
  store.settledIds.clear();
  notify();
}

function permissionTitleKey(request: Goat2PreviewPermissionRequest): WebTranslationKey {
  if (request.kind === "media") {
    const hasCamera = request.mediaDevices?.includes("camera") ?? false;
    const hasMic = request.mediaDevices?.includes("microphone") ?? false;
    if (hasCamera && hasMic) return "browser.permissions.cameraAndMic";
    if (hasCamera) return "browser.permissions.camera";
    if (hasMic) return "browser.permissions.microphone";
    return "browser.permissions.media";
  }
  if (request.kind === "geolocation") return "browser.permissions.location";
  if (request.kind === "clipboard-read") return "browser.permissions.clipboard";
  return "browser.permissions.openExternal";
}

function decisionLabelKey(decision: Goat2PreviewPermissionDecision): WebTranslationKey {
  if (decision === "allow-once") return "browser.permissions.allowOnce";
  if (decision === "allow-origin") return "browser.permissions.allowOrigin";
  return "browser.permissions.deny";
}

function PermissionKindIcon({ kind }: { readonly kind: Goat2PreviewPermissionRequest["kind"] }) {
  if (kind === "media") return <CameraIcon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />;
  if (kind === "openExternal") {
    return <ExternalLinkIcon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />;
  }
  return <ShieldIcon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />;
}

export function BrowserPermissionDock(props: {
  readonly bridge?: Goat2PreviewPermissionsBridge | null;
}) {
  const t = useWebT();
  const pending = usePendingBrowserPermissions(props.bridge);
  const [submittingId, setSubmittingId] = useState<string | null>(null);
  const active = pending[0] ?? null;
  if (!active) return null;

  const bridge = props.bridge !== undefined ? props.bridge : resolveDefaultPermissionsBridge();
  const busy = submittingId === active.requestId;

  const respond = (decision: Goat2PreviewPermissionResponseDecision) => {
    if (!bridge || busy) return;
    setSubmittingId(active.requestId);
    const requestId = active.requestId;
    void Promise.resolve(bridge.respond(requestId, decision)).then(
      () => {
        removePending(requestId);
        setSubmittingId((prev) => (prev === requestId ? null : prev));
      },
      (error) => {
        setSubmittingId((prev) => (prev === requestId ? null : prev));
        const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
        toastManager.add({
          type: "error",
          title: t("browser.permissions.respondFailed"),
          description: detail,
        });
      },
    );
  };

  const secondaryDetail = active.externalUrl ?? active.detail;

  return (
    <section
      role="region"
      aria-label={t("browser.permissions.dockAria")}
      data-browser-permission-dock=""
      data-permission-kind={active.kind}
      className="fixed bottom-4 left-4 z-50 w-80 max-w-[calc(100vw-2rem)] rounded-xl border border-border bg-popover p-3 text-popover-foreground shadow-md"
    >
      <div className="flex items-start gap-2">
        <div className="mt-0.5">
          <PermissionKindIcon kind={active.kind} />
        </div>
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate text-[length:max(12px,0.75rem)] font-semibold text-foreground">
              {t(permissionTitleKey(active))}
            </span>
            <div className="flex shrink-0 items-center gap-1">
              {pending.length > 1 ? (
                <span
                  data-permission-queue-count=""
                  className="text-[length:max(12px,0.75rem)] tabular-nums text-muted-foreground"
                >
                  {`1 / ${pending.length}`}
                </span>
              ) : null}
              <button
                type="button"
                aria-label={t("browser.permissions.dismiss")}
                disabled={busy}
                onClick={() => respond("dismiss")}
                className="flex size-5 items-center justify-center rounded-lg text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-accent hover:text-foreground disabled:opacity-50"
              >
                <XIcon aria-hidden="true" className="size-3.5" />
              </button>
            </div>
          </div>
          {/* In full: whoever asks is recognised by the end of the host. */}
          <p className="break-all text-[length:max(12px,0.75rem)] text-muted-foreground">
            {active.origin}
          </p>
          {active.message ? (
            <p className="text-[length:max(12px,0.75rem)] leading-snug text-foreground/90">{active.message}</p>
          ) : null}
          {secondaryDetail ? (
            <p className="max-h-24 overflow-y-auto break-all font-mono text-[length:max(12px,0.75rem)] text-muted-foreground">
              {secondaryDetail}
            </p>
          ) : null}
        </div>
      </div>
      <div className="mt-2.5 flex flex-wrap items-center justify-end gap-1.5">
        {active.choices.map((decision) => (
          <Button
            key={decision}
            type="button"
            size="xs"
            variant={decision === "allow-once" ? "default" : decision === "allow-origin" ? "secondary" : "outline"}
            disabled={busy}
            data-permission-decision={decision}
            onClick={() => respond(decision)}
          >
            {t(decisionLabelKey(decision))}
          </Button>
        ))}
      </div>
    </section>
  );
}
