// window.goat.ai on the shell's side (docs/design/artifacts-p2-p4.md section 3): one session per rendered frame. The frame
// may ask for complete, json and limits; the bridge handle, a person's Allow, Turn off, Pause and Resume stay here. Calls
// that need consent wait for the person's answer, and calls run one after the other, because the host runs one per artifact.
import type { ArtifactRender } from "@goat2/contracts-rs";

const FRAME_OPS = new Set(["complete", "json", "limits"]);
/** Calls of one frame that may wait at once; more are answered busy. */
export const MAX_WAITING_CALLS = 8;

export interface AiMessage {
  readonly type: "goat.ai";
  readonly id: number;
  readonly op: string;
  readonly args: Record<string, unknown>;
}

export interface AiReply {
  readonly ok: boolean;
  readonly value?: unknown;
  readonly code?: string;
}

/** A frame's AI call as its bootstrap sends it; null for anything else, a person's own operations among them. */
export function readAiMessage(data: unknown): AiMessage | null {
  if (!data || typeof data !== "object") return null;
  const m = data as Record<string, unknown>;
  if (m.type !== "goat.ai" || typeof m.id !== "number" || !Number.isSafeInteger(m.id)) return null;
  if (typeof m.op !== "string" || !FRAME_OPS.has(m.op)) return null;
  return { type: "goat.ai", id: m.id, op: m.op, args: m.args && typeof m.args === "object" ? (m.args as Record<string, unknown>) : {} };
}

export interface AiStatus {
  readonly allowed: boolean;
  readonly paused: boolean;
  readonly changedSinceConsent: boolean;
  readonly callsLeftToday: number;
  readonly callsPerDay: number;
  readonly model: string | null;
  /** Why no model can answer; null when one can. */
  readonly unavailable: string | null;
}

export interface AiView {
  /** null until the host answered. */
  readonly status: AiStatus | null;
  /** The page asked and waits for the person. */
  readonly asking: boolean;
  readonly busy: boolean;
  readonly failed: boolean;
}

export type AiPersonOp = "allow" | "stop" | "pause" | "resume";

export class ArtifactAiSession {
  private view: AiView = { status: null, asking: false, busy: false, failed: false };
  private readonly listeners = new Set<() => void>();
  private tail: Promise<unknown> = Promise.resolve();
  private waiting = 0;
  private declined = false;
  private closed = false;
  private answered: ((allowed: boolean) => void)[] = [];

  private readonly fetcher: typeof fetch;
  private readonly base: string | null;
  private readonly handle: string;
  private readonly frameGeneration: number;
  constructor(fetcher: typeof fetch, base: string | null, render: ArtifactRender) {
    this.fetcher = fetcher;
    this.base = base;
    this.handle = render.bridgeHandle ?? "";
    this.frameGeneration = render.frameGeneration;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  readonly getSnapshot = (): AiView => this.view;
  readonly read = readAiMessage;

  private set(next: Partial<AiView>): void {
    this.view = { ...this.view, ...next };
    for (const listener of this.listeners) listener();
  }

  private async post(op: string, args: Record<string, unknown> = {}): Promise<AiReply> {
    if (!this.base || !this.handle) return { ok: false, code: "ai_unavailable" };
    try {
      const response = await this.fetcher(this.base + "/api/artifacts/ai/" + op, {
        method: "POST",
        headers: { "content-type": "application/json", authorization: "Bearer " + this.handle },
        body: JSON.stringify({ ...args, frameGeneration: this.frameGeneration }),
        credentials: "omit",
        cache: "no-store",
      });
      const json = (await response.json().catch(() => null)) as Record<string, unknown> | null;
      if (!response.ok) return { ok: false, code: typeof json?.code === "string" ? json.code : "ai_failed" };
      return { ok: true, value: json?.value ?? null };
    } catch {
      return { ok: false, code: "ai_failed" };
    }
  }

  /** Reads the state the bar shows. */
  async refresh(): Promise<void> {
    const reply = await this.post("status");
    if (reply.ok && !this.closed) this.set({ status: reply.value as AiStatus });
  }

  /** The person's own operations: only the bar calls this. */
  async act(op: AiPersonOp): Promise<void> {
    this.set({ busy: true, failed: false });
    const reply = await this.post(op);
    if (this.closed) return;
    this.set({ busy: false, failed: !reply.ok, ...(reply.ok ? { status: reply.value as AiStatus } : {}) });
    if (reply.ok && op === "allow") { this.declined = false; this.answer(true); }
  }

  /** Not now: the page's waiting calls end, and it does not ask again until the person allows it. */
  decline(): void {
    this.declined = true;
    this.answer(false);
  }

  private answer(allowed: boolean): void {
    const waiting = this.answered;
    this.answered = [];
    this.set({ asking: false });
    for (const resolve of waiting) resolve(allowed);
  }

  /** One call of the frame. */
  call(message: AiMessage): Promise<AiReply> {
    if (this.closed) return Promise.resolve({ ok: false, code: "stale_frame" });
    if (this.waiting >= MAX_WAITING_CALLS) return Promise.resolve({ ok: false, code: "busy" });
    this.waiting += 1;
    // Limits need no turn: a page may ask while the person decides.
    if (message.op === "limits") return this.post("limits").finally(() => { this.waiting -= 1; });
    const args: Record<string, unknown> = {};
    if (typeof message.args.prompt === "string") args.prompt = message.args.prompt;
    if (message.op === "json" && message.args.schema !== undefined) args.schema = message.args.schema;
    const run = this.tail.then(() => this.run(message.op, args)).finally(() => { this.waiting -= 1; });
    this.tail = run;
    return run;
  }

  private async run(op: string, args: Record<string, unknown>): Promise<AiReply> {
    for (;;) {
      if (this.closed) return { ok: false, code: "stale_frame" };
      const reply = await this.post(op, args);
      void this.refresh();
      if (reply.ok || reply.code !== "ai_consent_required" || this.declined || this.closed) return reply;
      const allowed = await new Promise<boolean>((resolve) => {
        this.answered.push(resolve);
        this.set({ asking: true });
      });
      if (!allowed) return reply;
    }
  }

  /** The frame is gone: nothing waits for the person any more. */
  close(): void {
    this.closed = true;
    this.answer(false);
  }
}
