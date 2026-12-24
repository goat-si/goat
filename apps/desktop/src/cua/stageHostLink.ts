// The host's side of the stage: which window an agent holds in front, and moving that window.
import type { CuaHostTarget } from "./cuaSafetyBridge.ts";
import type { ForegroundWindow, RestoreStatus, StageFrame } from "./autoStageCoordinator.ts";

const STAGE = "/api/computer-use/stage";
/** The host answers a placement within about 4 s, longer only while an app does not respond. */
const REQUEST_TIMEOUT_MS = 5_000;
const RECONNECT_MS = [500, 2_000, 10_000] as const;
const MAX_LINE = 4_096;

export interface StageHostLink {
  /** null, or watch false, ends the subscription and reports no window. */
  update(host: CuaHostTarget | null, watch: boolean): void;
  place(target: ForegroundWindow, frame: StageFrame): Promise<StageFrame | "busy" | null>;
  restore(): Promise<RestoreStatus | null>;
}

export interface StageHostLinkDeps {
  readonly onForeground: (target: ForegroundWindow | null) => void;
  readonly fetch: typeof globalThis.fetch;
  readonly setTimer: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimer: (handle: unknown) => void;
  readonly log: (line: string) => void;
}

const record = (value: unknown): Record<string, unknown> | null =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
const isId = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) > 0;

/** undefined: not a foreground line. */
export function parseForegroundLine(line: string): ForegroundWindow | null | undefined {
  try {
    const value = record(JSON.parse(line));
    if (value === null || !("foreground" in value)) return undefined;
    const window = record(value["foreground"]);
    if (window === null) return null;
    const { pid, windowId } = window;
    return isId(pid) && isId(windowId) ? { pid, windowId } : null;
  } catch {
    return undefined;
  }
}

function parseFrame(value: unknown): StageFrame | null {
  const frame = record(value);
  if (frame === null) return null;
  const { x, y, w, h } = frame;
  return [x, y, w, h].every((side) => typeof side === "number" && Number.isFinite(side)) ? (frame as unknown as StageFrame) : null;
}

export function createStageHostLink(deps: StageHostLinkDeps): StageHostLink {
  let host: CuaHostTarget | null = null;
  let subscription: AbortController | null = null;
  let retry: unknown = null;
  let attempt = 0;

  const send = (target: CuaHostTarget, path: string, init: RequestInit) =>
    deps.fetch(`http://127.0.0.1:${target.port}${STAGE}${path}`, {
      ...init,
      headers: { ...(init.headers as Record<string, string>), Authorization: `Bearer ${target.token}` },
    });

  const post = async (path: string, body?: unknown): Promise<Record<string, unknown> | null> => {
    if (host === null) return null;
    const timeout = new AbortController();
    const timer = deps.setTimer(() => timeout.abort(), REQUEST_TIMEOUT_MS);
    try {
      const answer = await send(host, path, {
        method: "POST",
        signal: timeout.signal,
        ...(body === undefined ? {} : { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }),
      });
      return answer.ok ? record(await answer.json()) : null;
    } catch (error) {
      deps.log(`auto-stage: ${path} failed: ${String(error)}`);
      return null;
    } finally {
      deps.clearTimer(timer);
    }
  };

  const read = async (target: CuaHostTarget, signal: AbortSignal): Promise<void> => {
    const answer = await send(target, "/foreground", { signal });
    if (!answer.ok || answer.body === null) return;
    const decoder = new TextDecoder();
    let rest = "";
    for await (const chunk of answer.body as unknown as AsyncIterable<Uint8Array>) {
      if (signal.aborted) return;
      const lines = (rest + decoder.decode(chunk, { stream: true })).split("\n");
      rest = lines.pop() ?? "";
      if (rest.length > MAX_LINE) return;
      for (const line of lines) {
        const foreground = parseForegroundLine(line);
        if (foreground === undefined) continue;
        attempt = 0;
        deps.onForeground(foreground);
      }
    }
  };

  const subscribe = (target: CuaHostTarget): void => {
    const current = new AbortController();
    subscription = current;
    void read(target, current.signal)
      .catch(() => undefined)
      .then(() => {
        if (current.signal.aborted) return;
        deps.onForeground(null);
        const delay = RECONNECT_MS[attempt] ?? 30_000;
        attempt += 1;
        retry = deps.setTimer(() => subscribe(target), delay);
      });
  };

  return {
    update(next, watch) {
      host = next;
      subscription?.abort();
      subscription = null;
      if (retry !== null) deps.clearTimer(retry);
      retry = null;
      attempt = 0;
      deps.onForeground(null);
      if (next !== null && watch) subscribe(next);
    },
    async place(target, frame) {
      const answer = await post("/place", { ...target, frame });
      if (answer?.["status"] === "refused" && answer["code"] === "busy") return "busy";
      return answer?.["status"] === "placed" ? parseFrame(answer["frame"]) : null;
    },
    async restore() {
      const status = (await post("/restore"))?.["status"];
      return status === "restored" || status === "left" || status === "none" || status === "pending" ? status : null;
    },
  };
}
