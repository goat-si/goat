// A small client for one local goat2-host socket (/ws, Authorization: Bearer from host.json), for
// scripts/mobile-paired-e2e.ts. It sends ClientFrames as JSON and waits for their command_result or subscription
// frames; the token never appears in an error it throws.

type Frame = Record<string, unknown> & { readonly type?: string };
type Waiter = { readonly match: (f: Frame) => boolean; readonly resolve: (f: Frame) => void; readonly reject: (e: Error) => void; readonly timer: ReturnType<typeof setTimeout> };

export class HostCommandError extends Error {
  readonly frameType: string;
  readonly reason: string;
  constructor(frameType: string, reason: string, message: string) {
    super(frameType + ": " + reason + ": " + message);
    this.name = "HostCommandError";
    this.frameType = frameType;
    this.reason = reason;
  }
}

export class HostSocket {
  private seq = 0;
  private readonly waiters = new Set<Waiter>();
  private readonly listeners = new Set<(f: Frame) => void>();
  private closed = false;
  private readonly ws: WebSocket;

  private constructor(ws: WebSocket) {
    this.ws = ws;
    ws.addEventListener("message", (event) => {
      let frame: Frame;
      try {
        frame = JSON.parse(String(event.data)) as Frame;
      } catch {
        return;
      }
      if (frame.type === "ping") {
        this.send({ type: "pong", at: frame.at });
        return;
      }
      for (const l of this.listeners) l(frame);
      for (const w of [...this.waiters]) {
        if (w.match(frame)) {
          clearTimeout(w.timer);
          this.waiters.delete(w);
          w.resolve(frame);
        }
      }
    });
    ws.addEventListener("close", () => {
      this.closed = true;
      for (const w of this.waiters) {
        clearTimeout(w.timer);
        w.reject(new Error("host socket closed"));
      }
      this.waiters.clear();
    });
  }

  static connect(port: number, token: string, timeoutMs = 10_000): Promise<HostSocket> {
    // Node's WebSocket (undici) takes headers in its init; the DOM type does not know them.
    const Ctor = WebSocket as unknown as new (url: string, init: { headers: Record<string, string> }) => WebSocket;
    const ws = new Ctor("ws://127.0.0.1:" + port + "/ws", { headers: { authorization: "Bearer " + token } });
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        ws.close();
        reject(new Error("timed out connecting to the scratch host socket"));
      }, timeoutMs);
      ws.addEventListener("open", () => {
        clearTimeout(timer);
        resolve(new HostSocket(ws));
      });
      ws.addEventListener("error", () => {
        clearTimeout(timer);
        reject(new Error("could not connect to the scratch host socket on port " + port));
      });
    });
  }

  nextId(prefix: string): string {
    this.seq += 1;
    return "mpe-" + prefix + "-" + this.seq + "-" + Date.now().toString(36);
  }

  send(frame: Frame): void {
    if (this.closed) throw new Error("host socket closed");
    this.ws.send(JSON.stringify(frame));
  }

  /** Every frame from now on, until the returned function is called. */
  listen(listener: (f: Frame) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  waitFor(match: (f: Frame) => boolean, timeoutMs: number, what: string): Promise<Frame> {
    return new Promise((resolve, reject) => {
      const waiter: Waiter = {
        match,
        resolve,
        reject,
        timer: setTimeout(() => {
          this.waiters.delete(waiter);
          reject(new Error("timed out after " + timeoutMs + " ms waiting for " + what));
        }, timeoutMs),
      };
      this.waiters.add(waiter);
    });
  }

  /** Sends a command frame (reqId and clientRequestId filled in) and returns its command_result value. */
  async command(frame: Frame, timeoutMs = 30_000): Promise<Record<string, unknown>> {
    const reqId = this.nextId(String(frame.type));
    const full = { clientRequestId: this.nextId("req"), ...frame, reqId };
    const answer = this.waitFor(
      (f) => (f.type === "command_result" || f.type === "error") && f.reqId === reqId,
      timeoutMs,
      String(frame.type) + " result",
    );
    this.send(full);
    const result = await answer;
    if (result.type === "error") {
      throw new HostCommandError(String(frame.type), String(result.code ?? "error"), String(result.message ?? ""));
    }
    if (result.ok !== true) {
      const err = (result.error ?? {}) as { reason?: string; code?: string; message?: string };
      throw new HostCommandError(String(frame.type), String(err.reason || err.code || "refused"), String(err.message ?? ""));
    }
    return (result.value ?? {}) as Record<string, unknown>;
  }

  /** Starts a subscription and returns its id and first frame of firstType. */
  async subscribe(frame: Frame, firstType: string, timeoutMs = 30_000): Promise<{ subId: string; first: Frame }> {
    const subId = this.nextId(String(frame.type));
    const first = this.waitFor((f) => f.subId === subId && (f.type === firstType || f.type === "error"), timeoutMs, firstType);
    this.send({ ...frame, subId });
    const got = await first;
    if (got.type === "error") throw new HostCommandError(String(frame.type), String(got.code ?? "error"), String(got.message ?? ""));
    return { subId, first: got };
  }

  close(): void {
    if (!this.closed) this.ws.close();
    this.closed = true;
  }
}
