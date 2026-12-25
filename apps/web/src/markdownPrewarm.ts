// PRD Part 5-02 §2.6 (H2-#10): one idle-time warm-up of the markdown parser and the syntax highlighter after the
// app's first frame, so the first thread opened does not pay their module start-up and JIT warm-up. It runs once per
// page: one requestIdleCallback (or one timeout where the browser has none), never a repeating timer. The heavy modules
// load only inside the callback, through import(), so the entry chunk holds none of them (entryIsolation.ts).
type IdleCallbackHost = {
  readonly requestIdleCallback?: (callback: () => void, options?: { readonly timeout: number }) => unknown;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
};

/** The longest the warm-up waits for an idle period before it runs anyway. */
const PREWARM_IDLE_TIMEOUT_MS = 4_000;
/** Without requestIdleCallback (Safari), the warm-up runs once this long after the first frame. */
const PREWARM_FALLBACK_DELAY_MS = 1_000;

let scheduled = false;

async function prewarmMarkdown(): Promise<void> {
  const [{ prewarmChatMarkdown }, { TIMELINE_PARTS }, { DOCK_PANELS }, { default: GitActionsControl }] = await Promise.all([
    import("./components/ChatMarkdown.tsx"),
    import("./components/chat/deferredTimelineParts.tsx"),
    import("./dock/deferredDockPanels.tsx"),
    import("./components/GitActionsControl.tsx"),
  ]);
  // A part whose chunk did not load is fetched again when a row, the dock or the thread details draw it.
  for (const part of [...TIMELINE_PARTS, ...DOCK_PANELS, GitActionsControl]) part.preload().catch(() => undefined);
  await prewarmChatMarkdown();
}

/** Schedules the warm-up once per page; returns false when it was already scheduled. */
export function scheduleMarkdownPrewarm(
  run: () => Promise<void> = prewarmMarkdown,
  host: IdleCallbackHost = globalThis,
): boolean {
  if (scheduled) return false;
  scheduled = true;
  // A failed warm-up changes nothing: the first message parses and highlights as it always did.
  const start = () => {
    run().catch(() => undefined);
  };
  if (typeof host.requestIdleCallback === "function") {
    host.requestIdleCallback(start, { timeout: PREWARM_IDLE_TIMEOUT_MS });
  } else {
    host.setTimeout(start, PREWARM_FALLBACK_DELAY_MS);
  }
  return true;
}
