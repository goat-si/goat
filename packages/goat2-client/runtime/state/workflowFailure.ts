// One readable line out of an agent's raw error: no escape codes, stack frames or trace headers. The Rust client core has
// the same rules (crates/goat2-client-core/src/domains/workflows/errors.rs).

/** Characters of a cleaned failure. */
const FAILURE_MAX_CHARS = 160;
/** Most of a raw error that is read. The host sends at most 500 characters. */
const RAW_MAX_CHARS = 4_000;
const ESC = 0x1b;
const BEL = 0x07;

/** The line of `raw` that says what went wrong. Null when it holds nothing but a stack trace. */
export function cleanWorkflowFailure(raw: string): string | null {
  let inTrace = false;
  for (const whole of stripControls(raw.slice(0, RAW_MAX_CHARS)).split("\n")) {
    const indented = whole.startsWith(" ") || whole.startsWith("\t");
    const line = whole.trim();
    if (line === "") continue;
    if (isTraceHeader(line)) {
      inTrace = true;
      continue;
    }
    // The indented lines of a trace are frames and the source they quote.
    if (isFrame(line) || (inTrace && indented)) continue;
    const words = cutInlineFrames(line).split(/\s/u).filter(Boolean);
    if (words.length > 0) return shorten(words.join(" "));
  }
  return null;
}

function shorten(line: string): string {
  const chars = [...line];
  return chars.length <= FAILURE_MAX_CHARS ? line : `${chars.slice(0, FAILURE_MAX_CHARS - 1).join("").trimEnd()}…`;
}

/** Without terminal escape sequences and control characters. Line breaks and tabs stay. */
function stripControls(raw: string): string {
  let out = "";
  for (let i = 0; i < raw.length; i++) {
    const code = raw.charCodeAt(i);
    if (code === ESC) {
      const kind = raw[i + 1];
      i++;
      if (kind === "[") {
        // CSI: parameters up to a final byte.
        while (i + 1 < raw.length) {
          const final = raw.charCodeAt(++i);
          if (final >= 0x40 && final <= 0x7e) break;
        }
      } else if (kind === "]") {
        // OSC: up to BEL or ESC \.
        while (i + 1 < raw.length) {
          const next = raw.charCodeAt(++i);
          if (next === BEL) break;
          if (next === ESC && raw[i + 1] === "\\") {
            i++;
            break;
          }
        }
      }
      continue;
    }
    if (raw[i] === "\r") {
      if (raw[i + 1] !== "\n") out += "\n";
      continue;
    }
    if (raw[i] === "\n" || raw[i] === "\t") out += raw[i];
    else if (code >= 0x20 && !(code >= 0x7f && code <= 0x9f)) out += raw[i];
  }
  return out;
}

/** A line that announces a trace and says nothing about the error itself. */
function isTraceHeader(line: string): boolean {
  const lower = line.toLowerCase();
  return (
    line.startsWith("Traceback (most recent call last)") ||
    lower === "stack backtrace:" ||
    lower === "stack trace:" ||
    (line.startsWith("goroutine ") && line.endsWith("]:")) ||
    (line.startsWith("thread '") && line.includes("' panicked at ")) ||
    line.startsWith("note: run with `RUST_BACKTRACE")
  );
}

const allDigits = (value: string): boolean => value !== "" && [...value].every((char) => char >= "0" && char <= "9");

/** One stack frame of JavaScript, Java, .NET, Python, Rust or Go. */
function isFrame(line: string): boolean {
  if (line.startsWith("at ")) {
    const place = line.slice(3);
    return (
      endsWithPosition(place) ||
      place.includes("node:internal") ||
      (place.endsWith(")") && (place.includes(".java") || place.includes("(<"))) ||
      (place.includes(") in ") && place.includes(":line "))
    );
  }
  if (line.startsWith('File "') && line.includes('", line ')) return true;
  if (line.startsWith("... ") && line.endsWith(" more")) return true;
  if (line.startsWith("node:internal") || (line.startsWith("/") && line.includes(".go:"))) return true;
  // "12: core::panicking::panic"
  const split = line.indexOf(": ");
  if (split < 0) return false;
  const symbol = line.slice(split + 2);
  return allDigits(line.slice(0, split)) && symbol.includes("::") && !symbol.includes(" ");
}

/** Ends with `:<line>` or `:<line>:<column>` after a file or address, maybe in parentheses. */
function endsWithPosition(raw: string): boolean {
  const place = raw.endsWith(")") ? raw.slice(0, -1) : raw;
  const split = place.lastIndexOf(":");
  if (split < 0 || !allDigits(place.slice(split + 1))) return false;
  const file = place.slice(0, split);
  return ["/", "\\", ".", "(", ":"].some((mark) => file.includes(mark));
}

/** `line` up to the first stack frame written behind the message on the same line. */
function cutInlineFrames(line: string): string {
  for (let at = line.indexOf(" at "); at >= 0; at = line.indexOf(" at ", at + 1)) {
    const frame = line.slice(at + 1);
    const open = frame.indexOf("(");
    let end: number;
    // "at name (file:1:2)", where a name is at most a few words ("async Object.run").
    if (open >= 0 && frame.slice(0, open).split(/\s/u).filter(Boolean).length <= 4) {
      const close = frame.indexOf(")");
      end = close < 0 ? frame.length : close + 1;
    } else {
      const space = frame.indexOf(" ", 3);
      end = space < 0 ? frame.length : space;
    }
    if (isFrame(frame.slice(0, end))) return line.slice(0, at);
  }
  return line;
}
