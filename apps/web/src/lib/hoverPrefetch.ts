// Hover-intent prefetch (P14-2): a pointer or keyboard focus resting on a control for HOVER_PREFETCH_DELAY_MS starts
// the load its click would start, so the click opens what is already here. Never on a connection that spends the
// reader's data or is slow (Save-Data, cellular, 3G or slower), and never more than one pending timer per control.

/** How long a pointer or focus must rest on a control before its load starts. */
export const HOVER_PREFETCH_DELAY_MS = 120;

/** The parts of the Network Information API (`navigator.connection`) a speculative load reads. */
export interface ConnectionHints {
  readonly saveData?: boolean | undefined;
  readonly effectiveType?: string | undefined;
  readonly type?: string | undefined;
}

const SLOW_EFFECTIVE_TYPES: ReadonlySet<string> = new Set(["slow-2g", "2g", "3g"]);

/**
 * Whether a load the reader has not asked for yet may run on this connection: not with Save-Data on, on a cellular
 * link, or at an effective 3G or slower. A browser without the Network Information API (Safari, Firefox) loads.
 */
export function allowsSpeculativeLoad(connection: ConnectionHints | null | undefined): boolean {
  if (!connection) return true;
  if (connection.saveData === true || connection.type === "cellular") return false;
  return connection.effectiveType === undefined || !SLOW_EFFECTIVE_TYPES.has(connection.effectiveType);
}

/** The page's `navigator.connection`, when the browser has one. */
export function navigatorConnection(): ConnectionHints | undefined {
  if (typeof navigator === "undefined") return undefined;
  return (navigator as Navigator & { readonly connection?: ConnectionHints }).connection;
}

export interface HoverIntent {
  /** A pointer or focus came to rest: `load` runs after the delay unless cancelled. A second start while one waits does nothing. */
  readonly start: () => void;
  /** The pointer or focus left, or the control was pressed: drops the pending load. */
  readonly cancel: () => void;
  /** Ref callback for the control: its cleanup drops the pending load when the control leaves the page. */
  readonly ref: (node: Element | null) => () => void;
}

/**
 * One control's hover intent. The connection is read when the intent starts and again when the delay ends (it can
 * change in between); a refused one arms no timer and loads nothing. `load` itself decides whether anything is
 * still left to load (a load already in flight or done).
 */
export function createHoverIntent(
  load: () => void,
  options?: { readonly delayMs?: number; readonly connection?: () => ConnectionHints | null | undefined },
): HoverIntent {
  const delayMs = options?.delayMs ?? HOVER_PREFETCH_DELAY_MS;
  const connection = options?.connection ?? navigatorConnection;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const cancel = () => {
    if (timer === null) return;
    clearTimeout(timer);
    timer = null;
  };
  const start = () => {
    if (timer !== null || !allowsSpeculativeLoad(connection())) return;
    timer = setTimeout(() => {
      timer = null;
      if (allowsSpeculativeLoad(connection())) load();
    }, delayMs);
  };
  return { start, cancel, ref: () => cancel };
}
