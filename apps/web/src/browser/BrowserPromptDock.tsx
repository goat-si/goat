// Quiet non-modal browser prompt dock for person-owned `window.prompt()` dialogs (R3-A-P0-1).
// Uses a ref-counted external store + useSyncExternalStore (0 useEffect hooks) so subscribing to
// previewBridge.prompts.onRequest signals prompt-dock readiness to Electron main at app lifetime.
import { useRef, useState, useSyncExternalStore, type FormEvent, type KeyboardEvent } from "react";
import { MessageSquareIcon, XIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button";
import { toastManager } from "../components/ui/toast";
import {
  previewBridge,
  type Goat2PreviewPromptRequest,
  type Goat2PreviewPromptResponse,
  type Goat2PreviewPromptsBridge,
} from "../components/preview/previewBridge";
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
import { useWebT } from "../i18n/index";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

const EMPTY_PENDING: ReadonlyArray<Goat2PreviewPromptRequest> = [];

interface PromptsStore {
  readonly listeners: Set<() => void>;
  pending: ReadonlyArray<Goat2PreviewPromptRequest>;
  settledIds: Set<string>;
  activeBridge: Goat2PreviewPromptsBridge | null;
  offRequest: (() => void) | null;
  offSettled: (() => void) | null;
  generation: number;
}

const store: PromptsStore = {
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

function upsertPending(request: Goat2PreviewPromptRequest): void {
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

function attachBridge(bridge: Goat2PreviewPromptsBridge | null): void {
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

function resolveDefaultPromptsBridge(): Goat2PreviewPromptsBridge | null {
  return previewBridge?.prompts ?? null;
}

const NOOP_SUBSCRIBE = () => () => undefined;
const subscribeCache = new WeakMap<Goat2PreviewPromptsBridge, (listener: () => void) => () => void>();

function subscribeForPromptsBridge(
  bridge: Goat2PreviewPromptsBridge | null,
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

function getPromptsSnapshot(): ReadonlyArray<Goat2PreviewPromptRequest> {
  return store.pending;
}

function getEmptyPromptsSnapshot(): ReadonlyArray<Goat2PreviewPromptRequest> {
  return EMPTY_PENDING;
}

function usePendingBrowserPrompts(
  explicitBridge?: Goat2PreviewPromptsBridge | null,
): ReadonlyArray<Goat2PreviewPromptRequest> {
  const bridge = explicitBridge !== undefined ? explicitBridge : resolveDefaultPromptsBridge();
  return useSyncExternalStore(
    subscribeForPromptsBridge(bridge),
    getPromptsSnapshot,
    getEmptyPromptsSnapshot,
  );
}

/** Reset module-level prompts store between unit tests. */
export function resetBrowserPromptsStoreForTests(): void {
  detachBridge();
  store.pending = EMPTY_PENDING;
  store.settledIds.clear();
  notify();
}

function BrowserPromptCard(props: {
  readonly request: Goat2PreviewPromptRequest;
  readonly queueCount: number;
  readonly busy: boolean;
  readonly onRespond: (response: Goat2PreviewPromptResponse) => void;
}) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const sectionRef = useRef<HTMLElement | null>(null);
  const [value, setValue] = useState(props.request.defaultPromptText);

  useEscapeLayer({
    tier: "overlayPanel",
    enabled: true,
    claims: (event) => {
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return false;
      const section = sectionRef.current;
      if (!section) return false;
      const target = event.target instanceof Node ? event.target : null;
      const inside =
        (target !== null && section.contains(target)) ||
        (typeof document !== "undefined" && document.activeElement !== null && section.contains(document.activeElement));
      return inside && !escapeOwnedAbove(event.target);
    },
    onEscape: () => {
      props.onRespond({ accepted: false });
    },
  });

  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    props.onRespond({ accepted: true, value });
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.defaultPrevented) return;
    if (isImeComposingEvent(event) || event.key === "Process" || event.nativeEvent?.key === "Process") return;
    if (event.key !== "Escape") return;
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    if (escapeOwnedAbove(event.target)) return;
    event.preventDefault();
    event.stopPropagation();
    event.nativeEvent?.stopImmediatePropagation?.();
    props.onRespond({ accepted: false });
  };

  return (
    <section
      ref={sectionRef}
      role="region"
      aria-label={t("browser.prompt.dockAria")}
      data-browser-prompt-dock=""
      onKeyDown={handleKeyDown}
      className="fixed bottom-4 left-4 z-[51] w-80 max-w-[calc(100vw-2rem)] rounded-xl border border-border bg-popover p-3 text-popover-foreground shadow-md"
    >
      <form {...imeForm} onSubmit={handleSubmit} className="space-y-2.5">
        <div className="flex items-start gap-2">
          <div className="mt-0.5">
            <MessageSquareIcon aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
          </div>
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex items-center justify-between gap-2">
              <span className="truncate text-[length:max(12px,0.75rem)] font-semibold text-foreground">
                {t("browser.prompt.title")}
              </span>
              <div className="flex shrink-0 items-center gap-1">
                {props.queueCount > 1 ? (
                  <span
                    data-prompt-queue-count=""
                    className="text-[length:max(12px,0.75rem)] tabular-nums text-muted-foreground"
                  >
                    {`1 / ${props.queueCount}`}
                  </span>
                ) : null}
                <button
                  type="button"
                  aria-label={t("browser.prompt.cancel")}
                  disabled={props.busy}
                  onClick={() => props.onRespond({ accepted: false })}
                  className="flex size-5 items-center justify-center rounded-lg text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-accent hover:text-foreground disabled:opacity-50"
                >
                  <XIcon aria-hidden="true" className="size-3.5" />
                </button>
              </div>
            </div>
            {props.request.origin ? (
              <p className="truncate text-[length:max(12px,0.75rem)] text-muted-foreground">{props.request.origin}</p>
            ) : null}
            {props.request.message ? (
              <p className="break-words text-[length:max(12px,0.75rem)] leading-snug text-foreground/90">
                {props.request.message}
              </p>
            ) : null}
          </div>
        </div>
        <input
          type="text"
          autoFocus
          value={value}
          disabled={props.busy}
          data-browser-prompt-input=""
          aria-label={t("browser.prompt.inputLabel")}
          placeholder={t("browser.prompt.inputPlaceholder")}
          onChange={(event) => setValue(event.target.value)}
          className="h-8 w-full rounded-lg border border-input bg-background px-2.5 text-[length:max(12px,0.75rem)] text-foreground placeholder:text-muted-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring disabled:opacity-50"
        />
        <div className="flex items-center justify-end gap-1.5">
          <Button
            type="button"
            size="xs"
            variant="outline"
            disabled={props.busy}
            data-browser-prompt-cancel=""
            onClick={() => props.onRespond({ accepted: false })}
          >
            {t("browser.prompt.cancel")}
          </Button>
          <Button
            type="submit"
            size="xs"
            variant="default"
            disabled={props.busy}
            data-browser-prompt-submit=""
          >
            {t("browser.prompt.ok")}
          </Button>
        </div>
      </form>
    </section>
  );
}

export function BrowserPromptDock(props: {
  readonly bridge?: Goat2PreviewPromptsBridge | null;
}) {
  const t = useWebT();
  const pending = usePendingBrowserPrompts(props.bridge);
  const [submittingId, setSubmittingId] = useState<string | null>(null);
  const active = pending[0] ?? null;
  if (!active) return null;

  const bridge = props.bridge !== undefined ? props.bridge : resolveDefaultPromptsBridge();
  const busy = submittingId === active.requestId;

  const respond = (response: Goat2PreviewPromptResponse) => {
    if (!bridge || busy) return;
    setSubmittingId(active.requestId);
    const requestId = active.requestId;
    void Promise.resolve(bridge.respond(requestId, response)).then(
      () => {
        removePending(requestId);
        setSubmittingId((prev) => (prev === requestId ? null : prev));
      },
      (error) => {
        setSubmittingId((prev) => (prev === requestId ? null : prev));
        const detail =
          error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
        toastManager.add({
          type: "error",
          title: t("browser.prompt.respondFailed"),
          description: detail,
        });
      },
    );
  };

  return (
    <BrowserPromptCard
      key={active.requestId}
      request={active}
      queueCount={pending.length}
      busy={busy}
      onRespond={respond}
    />
  );
}
