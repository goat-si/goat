// Part 14 P14-0 bench mode, the preload's side (bundled into preload.cjs; bench/desktopBench.ts is main's side). The
// preload calls installPreloadBenchProbe only when main answered goat2:host-info with bench: true, which main does only
// when bench mode was asked for, and only to a trusted top frame. Without it this page gets no listener, observer or
// channel from here. Every timing is a duration on this renderer's own clock (event.timeStamp and performance.now()
// share it), sent to main as data; main never subtracts receipt times:
//   C8  a composer keydown, from this window capture listener (installed before any page script) to the window bubble
//       listener below, so the composer's own handlers run in between; a keydown that never bubbles back
//       (stopPropagation) is counted as missed;
//   A8  a composer keydown, from its timeStamp to the first task after the next animation frame;
//   A3  the Enter keydown that sends, to a new user row in the timeline (thread-created);
//   A4  the same keydown, to the first assistant row that was not on screen before and whose answer body has text
//       (first-word). The body is [data-thread-find-text="true"], which the timeline renders only once the message has
//       text: a row's hidden "GOAT" author heading, an empty streaming row and "(empty response)" are not a word.
// It reads the page through the same stable hooks the e2e suite uses: [data-testid="composer-editor"] (aria-disabled)
// and [data-timeline-row-kind="message"][data-message-role=...].

export interface BenchProbeElement {
  closest(selector: string): unknown;
  querySelector(selector: string): BenchProbeElement | null;
  getAttribute(name: string): string | null;
  focus(): void;
  contains(other: unknown): boolean;
  readonly textContent: string | null;
}

/** The page APIs the probe uses (the preload's globals; tests pass fakes). */
export interface BenchProbeDom {
  readonly addWindowListener: (type: "keydown", listener: (event: KeyboardEvent) => void, capture: boolean) => void;
  readonly querySelector: (selector: string) => BenchProbeElement | null;
  readonly querySelectorAll: (selector: string) => readonly BenchProbeElement[];
  readonly activeElement: () => unknown;
  readonly pathname: () => string;
  readonly now: () => number;
  readonly afterNextFrame: (run: () => void) => void;
  readonly observe: (onChange: () => void) => void;
  readonly isElement: (value: unknown) => value is BenchProbeElement;
}

export interface BenchProbeIpc {
  send(channel: string, payload: unknown): void;
  on(channel: string, listener: (event: unknown, payload: unknown) => void): unknown;
}

export interface BenchProbeDeps {
  readonly ipc: BenchProbeIpc;
  /** The host endpoint's status as the preload holds it: usable needs "ready". */
  readonly hostStatus: () => string;
  /** Calls back on every host endpoint change (the preload's own listener set). */
  readonly onHostChange: (listener: () => void) => void;
  /** process.getProcessMemoryInfo() of this renderer, KB. */
  readonly memory: () => Promise<{ readonly private: number }>;
  readonly dom: BenchProbeDom;
}

const COMPOSER = '[data-testid="composer-editor"]';
const USER_ROW = '[data-timeline-row-kind="message"][data-message-role="user"]';
const ANSWER_ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';
/** The answer body inside an assistant row (apps/web TimelineAssistantRows.tsx renders it only with message text). */
const ANSWER_TEXT = '[data-thread-find-text="true"]';
/** What the timeline shows for a finished answer with no text: not a first word. */
const EMPTY_RESPONSE = "(empty response)";
const MAX_TIMINGS = 10_000;

export function installBenchProbe(deps: BenchProbeDeps): void {
  const { dom } = deps;
  const report = (payload: Record<string, unknown>): void => deps.ipc.send("goat2:bench-renderer", payload);
  const handlerMs: number[] = [];
  const frameMs: number[] = [];
  const pending = new Map<KeyboardEvent, number>();
  let missed = 0;
  let usableSent = false;
  let sent: { readonly at: number; readonly path: string; readonly userRows: number; readonly answers: ReadonlySet<unknown> } | null = null;
  let createdSent = false;
  let wordSent = false;
  const inComposer = (target: unknown): boolean => dom.isElement(target) && target.closest(COMPOSER) !== null;
  const check = (): void => {
    if (!usableSent) {
      const composer = dom.querySelector(COMPOSER);
      if (composer !== null && composer.getAttribute("aria-disabled") !== "true" && deps.hostStatus() === "ready") {
        usableSent = true;
        report({ kind: "usable" });
      }
    }
    if (sent === null) return;
    const sinceSendMs = dom.now() - sent.at;
    if (!createdSent) {
      const rows = dom.querySelectorAll(USER_ROW).length;
      if (rows > sent.userRows || (rows > 0 && dom.pathname() !== sent.path)) {
        createdSent = true;
        report({ kind: "thread-created", sinceSendMs });
      }
    }
    if (!wordSent) {
      for (const row of dom.querySelectorAll(ANSWER_ROW)) {
        if (sent.answers.has(row)) continue;
        const text = (row.querySelector(ANSWER_TEXT)?.textContent ?? "").trim();
        if (text !== "" && text !== EMPTY_RESPONSE) {
          wordSent = true;
          report({ kind: "first-word", sinceSendMs });
          break;
        }
      }
    }
  };
  dom.observe(check);
  deps.onHostChange(check);
  dom.addWindowListener("keydown", (event) => {
    if (!inComposer(event.target)) return;
    // Keydowns that never bubbled back are counted at the next flush; bound them if no flush comes.
    if (pending.size >= MAX_TIMINGS) {
      missed += pending.size;
      pending.clear();
    }
    pending.set(event, dom.now());
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      sent = { at: event.timeStamp, path: dom.pathname(), userRows: dom.querySelectorAll(USER_ROW).length, answers: new Set(dom.querySelectorAll(ANSWER_ROW)) };
      createdSent = false;
      wordSent = false;
    }
    const at = event.timeStamp;
    dom.afterNextFrame(() => {
      if (frameMs.length < MAX_TIMINGS) frameMs.push(dom.now() - at);
    });
  }, true);
  dom.addWindowListener("keydown", (event) => {
    const start = pending.get(event);
    if (start === undefined) return;
    pending.delete(event);
    if (handlerMs.length < MAX_TIMINGS) handlerMs.push(dom.now() - start);
  }, false);
  deps.ipc.on("goat2:bench-command", (_event, command) => {
    const op = typeof command === "object" && command !== null ? (command as { op?: unknown }).op : undefined;
    if (op === "focus-composer") {
      const composer = dom.querySelector(COMPOSER);
      if (composer === null || composer.getAttribute("aria-disabled") === "true") {
        report({ kind: "focused", ok: false, reason: composer === null ? "no composer on screen" : "the composer is disabled" });
        return;
      }
      composer.focus();
      const ok = composer.contains(dom.activeElement());
      report({ kind: "focused", ok, reason: ok ? "" : "focus did not land in the composer" });
    } else if (op === "flush-keys") {
      // After the next frame, so the last keystroke's frame time has landed.
      dom.afterNextFrame(() => {
        missed += pending.size;
        pending.clear();
        report({ kind: "key-timings", handlerMs: handlerMs.splice(0), frameMs: frameMs.splice(0), missed });
      });
    } else if (op === "sample-memory") {
      deps.memory().then(
        (memory) => report({ kind: "memory", privateKb: memory.private }),
        (error: unknown) => report({ kind: "probe-error", reason: "getProcessMemoryInfo failed: " + String(error) }),
      );
    }
  });
  check();
}

/** The preload's entry: the page's real DOM, this renderer's memory info, the preload's IPC and host endpoint. */
export function installPreloadBenchProbe(ipc: BenchProbeIpc, hostStatus: () => string, hostListeners: { add(listener: () => void): unknown }): void {
  installBenchProbe({
    ipc,
    hostStatus,
    onHostChange: (listener) => void hostListeners.add(listener),
    memory: () => process.getProcessMemoryInfo(),
    dom: {
      addWindowListener: (type, listener, capture) => window.addEventListener(type, listener, capture),
      querySelector: (selector) => document.querySelector<HTMLElement>(selector),
      querySelectorAll: (selector) => [...document.querySelectorAll<HTMLElement>(selector)],
      activeElement: () => document.activeElement,
      pathname: () => location.pathname,
      now: () => performance.now(),
      afterNextFrame: (run) => void requestAnimationFrame(() => setTimeout(run, 0)),
      observe: (onChange) => new MutationObserver(onChange).observe(document, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["aria-disabled"] }),
      isElement: (value): value is BenchProbeElement => value instanceof Element,
    },
  });
}

