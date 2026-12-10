// Demo terminal transport. Each view reads its own attach and cursor through one connection-wide
// frame queue. When that queue fills, unread output stays in the bounded attach history.
import { TERMINAL_INPUT_OVERFLOW } from "./wire.ts";
import type { ClientFrame, FrameOf, TerminalFrame, TerminalSummary } from "./wire.ts";

const FRAME_LIMIT = 64;
const INPUT_LIMIT = 1024;
const REPLAY_CHUNK = 64 * 1024;
const HISTORY_BYTES = 512 * 1024;
const HISTORY_CHUNKS = 1024;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

type EndReason = FrameOf<TerminalFrame, "terminal_exited">["reason"];
type Recovery =
  | { type: "restart"; data: string }
  | { type: "final"; reason: EndReason }
  | { type: "error"; message: string };
type Follow = { type: "restart"; attach: Attach } | Exclude<Recovery, { type: "restart" }>;
type Attach = {
  epoch: number;
  position: number;
  history: { start: number; bytes: Uint8Array }[];
  end?: { reason: EndReason; exitCode?: number; follow?: Follow };
};
type Terminal = { summary: TerminalSummary; attach: Attach };
type View = {
  subId: string; terminalId: string; attach: Attach; position: number;
  first: boolean; reset: boolean; reported: boolean;
};
type Input = FrameOf<ClientFrame, "terminal_input" | "terminal_resize">;
type TerminalIo = {
  schedule: (run: () => void) => void;
  deliver: (frame: TerminalFrame) => void;
};

const retrying = (reason: EndReason) => reason === "signaled" || reason === "core_disconnected";
const continuation = (byte: number | undefined) => byte !== undefined && (byte & 0xc0) === 0x80;

function append(attach: Attach, data: string) {
  if (!data) return;
  const bytes = encoder.encode(data);
  attach.history.push({ start: attach.position, bytes });
  attach.position += bytes.length;
  const limit = attach.position - HISTORY_BYTES;
  // The chunk just pushed ends at position > limit, so it always stays and history is never empty here.
  let first = attach.history[0];
  while (first !== undefined && (attach.history.length > HISTORY_CHUNKS || first.start + first.bytes.length <= limit)) {
    attach.history.shift();
    first = attach.history[0];
  }
  if (first !== undefined && first.start < limit) {
    let skip = limit - first.start;
    while (continuation(first.bytes[skip])) skip++;
    first.bytes = first.bytes.slice(skip);
    first.start += skip;
  }
}

function read(view: View): { position: number; data: string; gap: boolean } {
  const { attach } = view;
  const chunk = attach.history.find(({ start, bytes }) => start + bytes.length > view.position);
  if (!chunk) return { position: attach.position, data: "", gap: false };
  const requested = view.position - chunk.start;
  let start = Math.max(0, requested);
  while (continuation(chunk.bytes[start])) start++;
  let end = Math.min(start + REPLAY_CHUNK, chunk.bytes.length);
  while (continuation(chunk.bytes[end])) end--;
  return { position: chunk.start + end, data: decoder.decode(chunk.bytes.subarray(start, end)), gap: start !== requested };
}

export class FakeTerminals {
  private terminals = new Map<string, Terminal>();
  private views = new Map<string, View>();
  private stopped = new Set<string>();
  /** Terminals a person closed: goat2-host removes their record and history from the core (terminal.rm), so the
   * thread's list no longer has them; a terminal that ended on its own stays listed, not live. */
  private removed = new Set<string>();
  /** Stopped terminals a new view asked for while input was still queued (goat2-host terminal/ws.rs `resume`). */
  private resume = new Set<string>();
  private frames: TerminalFrame[] = [];
  private inputs: Input[] = [];
  private delivering = false;
  private generation = 0;
  private nextId = 0;
  private nextEpoch = 0;
  private readonly io: TerminalIo;

  constructor(io: TerminalIo) { this.io = io; }

  private attach(data: string): Attach {
    const attach: Attach = { epoch: ++this.nextEpoch, position: 0, history: [] };
    append(attach, data);
    return attach;
  }

  open(
    frame: Pick<FrameOf<ClientFrame, "terminal_open">, "threadId" | "cols" | "rows" | "shell"> & Partial<FrameOf<ClientFrame, "terminal_open">>,
    cwd: string,
    shown: { title: string; banner: string } = { title: "Demo Terminal", banner: "GOAT demo terminal\r\n$ " },
  ): TerminalSummary {
    const terminalId = `t${++this.nextId}`;
    const summary: TerminalSummary = {
      terminalId, threadId: frame.threadId, cwd, argv: frame.shell?.length ? frame.shell : ["demo-shell"],
      title: shown.title, cols: frame.cols, rows: frame.rows, live: true,
    };
    this.terminals.set(terminalId, { summary, attach: this.attach(shown.banner) });
    return summary;
  }

  /** Whether the terminal still runs and no person closed it (the fake host's TUI hold reads it). */
  live(terminalId: string): boolean {
    return !this.removed.has(terminalId) && this.terminals.get(terminalId)?.summary.live === true;
  }

  list(threadId: string) {
    return [...this.terminals.values()].map((terminal) => terminal.summary)
      .filter((terminal) => terminal.threadId === threadId && !this.removed.has(terminal.terminalId));
  }

  close(terminalId: string) {
    const terminal = this.terminals.get(terminalId);
    if (!terminal) return false;
    this.removed.add(terminalId);
    if (terminal.summary.live) {
      if (terminal.attach.end) {
        terminal.attach.end.follow = { type: "final", reason: "killed" };
        terminal.summary = { ...terminal.summary, live: false };
        this.pump();
      } else this.end(terminalId, "killed");
    }
    return true;
  }

  /** goat2-host clear (v1 terminal.clear): the buffer starts again under a new epoch, every view of it resets to
   * empty, and nothing reaches the program. */
  clear(terminalId: string) {
    const terminal = this.terminals.get(terminalId);
    if (!terminal || this.removed.has(terminalId)) return false;
    Object.assign(terminal.attach, { epoch: ++this.nextEpoch, position: 0, history: [] });
    for (const view of this.views.values()) {
      if (view.attach === terminal.attach) Object.assign(view, { position: 0, first: true, reset: true });
    }
    this.pump();
    return true;
  }

  /** goat2-host restart (v1 terminal.restart): the old terminal is closed (its views get `killed`) and the same program
   * starts again in the same folder at the new grid, under a new id. Undefined for an unknown or removed terminal. */
  restart(terminalId: string, cols: number, rows: number): TerminalSummary | undefined {
    const old = this.terminals.get(terminalId);
    if (!old || this.removed.has(terminalId)) return undefined;
    this.close(terminalId);
    const { threadId, cwd, argv, title } = old.summary;
    return this.open({ threadId, cols, rows, shell: argv }, cwd, { title, banner: "GOAT demo terminal\r\n$ " });
  }

  /** Tests can pause the core after an attach ends and choose the result of its recovery. */
  end(terminalId: string, reason: EndReason, exitCode?: number) {
    const terminal = this.terminals.get(terminalId);
    if (!terminal || terminal.attach.end) throw new Error(`No active fake attach for ${terminalId}`);
    terminal.attach.end = exitCode === undefined ? { reason } : { reason, exitCode };
    if (!retrying(reason)) terminal.summary = { ...terminal.summary, live: false };
    this.pump();
  }

  /** Tests (MUX-3 e2e): the program prints data (OSC sequences included) as live output. */
  print(terminalId: string, data: string) {
    const terminal = this.terminals.get(terminalId);
    if (!terminal || terminal.attach.end) throw new Error(`No active fake attach for ${terminalId}`);
    append(terminal.attach, data);
    this.pump();
  }

  /** Tests (MUX-3 e2e): the ids and folders of the open terminals, in open order. */
  snapshot(): Array<{ readonly terminalId: string; readonly threadId: string; readonly cwd: string; readonly live: boolean }> {
    return [...this.terminals.values()].map(({ summary }) => ({ terminalId: summary.terminalId, threadId: summary.threadId, cwd: summary.cwd, live: summary.live }));
  }

  recover(terminalId: string, outcome: Recovery) {
    const terminal = this.terminals.get(terminalId);
    const end = terminal?.attach.end;
    if (!terminal || !end || !retrying(end.reason) || end.follow) {
      throw new Error(`No recovering fake attach for ${terminalId}`);
    }
    if (outcome.type === "restart") {
      terminal.attach = this.attach(outcome.data);
      end.follow = { type: "restart", attach: terminal.attach };
    } else {
      end.follow = outcome;
      if (outcome.type === "final") terminal.summary = { ...terminal.summary, live: false };
    }
    this.pump();
  }

  resetConnection() {
    this.generation++;
    this.views.clear();
    this.stopped.clear();
    this.resume.clear();
    this.frames = [];
    this.inputs = [];
    this.delivering = false;
  }

  unsubscribe(subId: string) { this.views.delete(subId); }

  subscribe({ subId, terminalId, after, cols, rows }: FrameOf<ClientFrame, "subscribe_terminal">) {
    if (!cols || !rows) {
      this.emit(this.error(terminalId, "cols and rows must be at least 1", subId));
      return;
    }
    // A new view ends the overflow episode once the queued input has been taken (at once if it has).
    if (this.stopped.has(terminalId)) {
      if (this.inputs.length === 0) {
        this.stopped.delete(terminalId);
        this.resume.delete(terminalId);
      } else this.resume.add(terminalId);
    }
    const terminal = this.terminals.get(terminalId);
    if (!terminal) {
      this.emit(this.error(terminalId, "No such terminal.", subId));
      return;
    }
    const attach = terminal.attach;
    const reset = after !== undefined && after.epoch !== attach.epoch;
    this.views.set(subId, {
      subId, terminalId, attach, reset, first: true,
      position: Math.min(reset ? 0 : after?.position ?? 0, attach.position),
      reported: attach.end?.follow?.type === "final",
    });
    this.pump();
  }

  input(frame: Input) {
    const { terminalId } = frame;
    // Like goat2-host terminal/ws.rs: one notice per overflow episode, later input dropped quietly.
    if (this.stopped.has(terminalId)) {
      if (!this.resume.has(terminalId) || this.inputs.length > 0) return;
      this.stopped.delete(terminalId);
      this.resume.delete(terminalId);
    }
    if (this.inputs.length === INPUT_LIMIT) {
      this.stopped.add(terminalId);
      this.emit({ type: "error", code: "terminal_error", message: terminalId + TERMINAL_INPUT_OVERFLOW });
      return;
    }
    this.inputs.push(frame);
    if (this.inputs.length !== 1) return;
    this.schedule(() => {
      for (const input of this.inputs.splice(0)) this.apply(input);
    });
  }

  private apply(input: Input) {
    const terminal = this.terminals.get(input.terminalId);
    if (!terminal) {
      this.emit(this.error(input.terminalId, "Terminal is not attached."));
    } else if (terminal.attach.end) {
      // An ended terminal takes no input and says nothing (goat2-host, v1 Manager.ts:2701-2702).
    } else if (input.type === "terminal_input") {
      append(terminal.attach, input.data.replaceAll("\r", "\r\n$ "));
      this.pump();
    } else if (input.cols && input.rows) {
      terminal.summary = { ...terminal.summary, cols: input.cols, rows: input.rows };
    }
  }

  private error(terminalId: string, message: string, subId?: string): FrameOf<TerminalFrame, "error"> {
    return { type: "error", code: "terminal_error", message: `${terminalId}: ${message}`, ...(subId === undefined ? {} : { subId }) };
  }

  private next(view: View): TerminalFrame | undefined {
    const { subId, terminalId, attach } = view;
    if (view.first || view.position < attach.position) {
      const { position, data, gap } = read(view);
      const reset = view.reset;
      Object.assign(view, { position, first: false, reset: false });
      return { type: "terminal_output", subId, terminalId, cursor: { epoch: attach.epoch, position }, data,
        ...(reset ? { reset } : {}), ...(gap ? { gap } : {}) };
    }
    const end = attach.end;
    if (!end) return;
    if (!view.reported) {
      view.reported = true;
      if (!retrying(end.reason)) this.views.delete(subId);
      return { type: "terminal_exited", subId, terminalId, reason: end.reason, ...(end.exitCode === undefined ? {} : { exitCode: end.exitCode }) };
    }
    if (!end.follow) return;
    if (end.follow.type === "restart") {
      Object.assign(view, { attach: end.follow.attach, position: 0, first: true, reset: true, reported: false });
      return this.next(view);
    }
    this.views.delete(subId);
    return end.follow.type === "error"
      ? this.error(terminalId, end.follow.message, subId)
      : { type: "terminal_exited", subId, terminalId, reason: end.follow.reason };
  }

  private pump() {
    while (this.frames.length < FRAME_LIMIT) {
      const before = this.frames.length;
      for (const view of this.views.values()) {
        const frame = this.next(view);
        if (frame) this.frames.push(frame);
        if (this.frames.length === FRAME_LIMIT) break;
      }
      if (before === this.frames.length) break;
    }
    if (this.delivering || this.frames.length === 0) return;
    this.delivering = true;
    this.schedule(() => {
      const generation = this.generation;
      for (const frame of this.frames.splice(0)) {
        if (this.generation !== generation) return;
        this.io.deliver(frame);
      }
      this.delivering = false;
      this.pump();
    });
  }

  private schedule(run: () => void) {
    const generation = this.generation;
    this.io.schedule(() => { if (this.generation === generation) run(); });
  }

  private emit(frame: TerminalFrame) {
    this.schedule(() => this.io.deliver(frame));
  }
}
