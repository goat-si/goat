// Deterministic Pen 2 machine-name slug helper: converts Unicode/Hangul/uppercase labels into a valid
// Pen node identifier (`^[a-z0-9][a-z0-9._-]{0,31}$`) so users typing non-ASCII names (e.g. Korean)
// get an instant 1-click ASCII network ID suggestion before submitting.

export const PEN_MACHINE_NAME_RE = /^[a-z0-9][a-z0-9._-]{0,31}$/;

const HANGUL_START = 0xac00;
const HANGUL_END = 0xd7a3;

// Revised Romanization of Korean (initial / medial / final jamo tables).
const INITIALS = [
  "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h",
] as const;
const MEDIALS = [
  "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we", "wi", "yu", "eu", "ui", "i",
] as const;
const FINALS = [
  "", "k", "k", "k", "n", "n", "n", "t", "l", "l", "l", "l", "l", "l", "l", "l", "m", "p", "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
] as const;

function romanizeHangul(input: string): string {
  const parts: string[] = [];
  for (const ch of input) {
    const code = ch.codePointAt(0);
    if (code !== undefined && code >= HANGUL_START && code <= HANGUL_END) {
      const offset = code - HANGUL_START;
      const initial = Math.floor(offset / 588);
      const medial = Math.floor((offset % 588) / 28);
      const final = offset % 28;
      parts.push((INITIALS[initial] ?? "") + (MEDIALS[medial] ?? "") + (FINALS[final] ?? ""));
    } else {
      parts.push(ch);
    }
  }
  return parts.join("");
}

/** True when `name` satisfies Pen's strict node-name contract (`1..=32` of `[a-z0-9._-]`, starting with `[a-z0-9]`). */
export function isValidPenMachineName(name: string): boolean {
  return PEN_MACHINE_NAME_RE.test(name);
}

/** Derive a valid Pen ASCII machine slug from a human display label (including Korean Hangul, accents, spaces,
 * and uppercase). Returns `null` if no ASCII letters/digits remain after normalization. */
export function derivePenMachineSlug(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const romanized = romanizeHangul(trimmed)
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/\.local$/, "")
    .replace(/['\u2019]/g, "");
  const parts: string[] = [];
  for (const ch of romanized) {
    if ((ch >= "a" && ch <= "z") || (ch >= "0" && ch <= "9") || ch === "_" || ch === ".") {
      parts.push(ch);
    } else if (parts[parts.length - 1] !== "-") {
      parts.push("-");
    }
  }
  const cleaned = parts.join("")
    .replace(/^[-_.]+/, "")
    .slice(0, 32)
    .replace(/[-_.]+$/, "");
  return isValidPenMachineName(cleaned) ? cleaned : null;
}
