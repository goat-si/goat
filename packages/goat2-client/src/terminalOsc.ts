// Terminal output scanning for the View Multiplexer (Part 7 MUX-3 §3-§4): a streaming OSC reader that survives a
// sequence split across output chunks, plus the ANSI stripping the chat bridge and titles share. Pure: no DOM.
//
// Reported: OSC 7 working folder (file:// or kitty-shell-cwd://), OSC 0/2 window title, OSC 133 (and 633) command
// start/done marks, OSC 9 / 777 notify / 99 desktop notifications, and OSC 9;4 progress (reported apart so the
// Needs-you gate can ignore it).

export type TerminalOscEvent =
  | { readonly kind: "cwd"; readonly host: string; readonly path: string }
  | { readonly kind: "title"; readonly text: string }
  | { readonly kind: "command"; readonly phase: "start" | "done"; readonly exitCode: number | null }
  | { readonly kind: "notify"; readonly source: "osc9" | "osc777" | "osc99"; readonly title: string; readonly body: string }
  | { readonly kind: "progress" };

export interface OscScanner {
  /** Feeds one output chunk; returns the sequences it completed, in order. */
  scan(chunk: string): TerminalOscEvent[];
  /** Forgets a half-read sequence (a new attach or history replay starts clean). */
  reset(): void;
}

/** Longest OSC payload kept; a longer unterminated one is dropped until its terminator. */
export const MAX_OSC_PAYLOAD = 4096;

const ESC = "\x1b";
const BEL = "\x07";

function decodePath(raw: string): string | null {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

/** An OSC 7 URI as host and absolute path, or null when it is not one. */
export function parseOsc7Uri(uri: string): { readonly host: string; readonly path: string } | null {
  const match = /^(?:file|kitty-shell-cwd):\/\/([^/]*)(\/.*)$/.exec(uri);
  if (!match) return null;
  const decoded = decodePath(match[2] ?? "");
  if (decoded === null) return null;
  const path = /^\/[A-Za-z]:[\\/]/.test(decoded) ? decoded.slice(1) : decoded;
  return { host: match[1] ?? "", path };
}

function exitCodeOf(raw: string | undefined): number | null {
  if (raw === undefined || !/^-?\d+$/.test(raw)) return null;
  return Number(raw);
}

function parsePayload(payload: string): TerminalOscEvent | null {
  const split = payload.indexOf(";");
  const code = split < 0 ? payload : payload.slice(0, split);
  const rest = split < 0 ? "" : payload.slice(split + 1);
  switch (code) {
    case "0":
    case "2":
      return { kind: "title", text: rest };
    case "7": {
      const cwd = parseOsc7Uri(rest);
      return cwd ? { kind: "cwd", ...cwd } : null;
    }
    case "133":
    case "633": {
      const [mark, exit] = rest.split(";");
      if (mark === "C") return { kind: "command", phase: "start", exitCode: null };
      if (mark === "D") return { kind: "command", phase: "done", exitCode: exitCodeOf(exit) };
      return null;
    }
    case "9":
      if (rest === "4" || rest.startsWith("4;")) return { kind: "progress" };
      return rest.length > 0 ? { kind: "notify", source: "osc9", title: "", body: rest } : null;
    case "777": {
      const [verb, title = "", ...body] = rest.split(";");
      return verb === "notify" ? { kind: "notify", source: "osc777", title, body: body.join(";") } : null;
    }
    case "99": {
      const meta = rest.slice(0, Math.max(0, rest.indexOf(";")));
      const text = rest.slice(rest.indexOf(";") + 1);
      if (rest.indexOf(";") < 0 || text.length === 0) return null;
      const part = /(?:^|:)p=([a-z]+)/.exec(meta)?.[1] ?? "title";
      if (part === "title") return { kind: "notify", source: "osc99", title: text, body: "" };
      if (part === "body") return { kind: "notify", source: "osc99", title: "", body: text };
      return null;
    }
    default:
      return null;
  }
}

type ScanMode = "ground" | "escape" | "osc" | "osc_escape";

export function createOscScanner(): OscScanner {
  let mode: ScanMode = "ground";
  // The OSC payload read so far, one entry per code unit, joined once when the sequence ends.
  let payload: string[] = [];
  let overflow = false;
  const finish = (events: TerminalOscEvent[]) => {
    if (!overflow) {
      const event = parsePayload(payload.join(""));
      if (event) events.push(event);
    }
    payload = [];
    overflow = false;
    mode = "ground";
  };
  return {
    scan(chunk) {
      const events: TerminalOscEvent[] = [];
      for (let i = 0; i < chunk.length; i += 1) {
        const char = chunk[i] as string;
        switch (mode) {
          case "ground":
            if (char === ESC) mode = "escape";
            else if (char === "\x9d") { mode = "osc"; payload = []; overflow = false; }
            break;
          case "escape":
            if (char === "]") { mode = "osc"; payload = []; overflow = false; }
            else mode = char === ESC ? "escape" : "ground";
            break;
          case "osc":
            if (char === BEL || char === "\x9c") finish(events);
            else if (char === ESC) mode = "osc_escape";
            else if (!overflow) {
              payload.push(char);
              if (payload.length > MAX_OSC_PAYLOAD) { overflow = true; payload = []; }
            }
            break;
          case "osc_escape":
            if (char === "\\") finish(events);
            else {
              // A new escape inside the payload ends this sequence unterminated: drop it and read the new one.
              payload = [];
              overflow = false;
              mode = char === "]" ? "osc" : "ground";
            }
            break;
        }
      }
      return events;
    },
    reset() {
      mode = "ground";
      payload = [];
      overflow = false;
    },
  };
}

// CSI, OSC (BEL or ST terminated), DCS/SOS/PM/APC strings, then any other two-character escape.
const ESCAPES = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][\s\S]*?(?:\x07|\x1b\\|$)|\x1b[PX^_][\s\S]*?(?:\x1b\\|$)|\x1b[ -/]*[0-~]?|\x9b[0-?]*[ -/]*[@-~]/g;

/** Terminal output as plain text: escapes removed, carriage returns and backspaces applied, other controls dropped. */
export function stripAnsi(text: string): string {
  const plain = text.replace(ESCAPES, "").replace(/\r\n/g, "\n");
  return plain
    .split("\n")
    .map((line) => {
      const parts = line.split("\r");
      let shown = "";
      for (const part of parts) {
        // Kept characters (code points); a backspace removes the last UTF-16 unit, as out.slice(0, -1) did.
        const kept: string[] = [];
        for (const char of part) {
          if (char === "\b") {
            const last = kept.pop();
            if (last !== undefined && last.length > 1) kept.push(last.slice(0, -1));
            continue;
          }
          const code = char.charCodeAt(0);
          if ((code < 0x20 && char !== "\t") || (code >= 0x7f && code <= 0x9f)) continue;
          kept.push(char);
        }
        const out = kept.join("");
        // A carriage return draws the next part over the start of the line.
        shown = out.length >= shown.length ? out : out + shown.slice(out.length);
      }
      return shown;
    })
    .join("\n");
}

/** Longest title kept, in code points. */
export const MAX_TERMINAL_TITLE_CHARS = 128;

/** A program-set title on one plain line, cut to 128 code points; null when nothing printable is left. */
export function sanitizeOscTitle(raw: string | null | undefined): string | null {
  if (typeof raw !== "string") return null;
  const line = stripAnsi(raw.replace(/[\r\n\t]+/g, " ")).replace(/\s+/g, " ").trim();
  if (line.length === 0) return null;
  const points = Array.from(line);
  return points.length > MAX_TERMINAL_TITLE_CHARS ? points.slice(0, MAX_TERMINAL_TITLE_CHARS).join("") : line;
}
