// Parity-Pair: crates/goat2-client-core/src/internal_delivery/assistant_reply.rs
// Raw leaf directives an agent leaks into its reply: a line that is only `::name{...}`. Codex writes them for its own
// client (`::browser-complete{title="..."}`). GOAT draws one of them, `::artifact-template{...}`; every other one is noise
// to a person. The rule itself is crates/goat2-contracts/src/leaf_directives.rs, with the same vectors.

const FENCE = /^ {0,3}(`{3,}(?!.*`)|~{3,})(.*)$/;
/** A whole directive line, or one that has only started; the name is the first group. */
const DIRECTIVE = /^ {0,3}::([a-z][a-z0-9_-]*)\{.*\}$/;
const PENDING = /^ {0,3}(?::|::|::([a-z][a-z0-9_-]*)(?:\{[^}]*)?)$/;
const SUPPORTED = "artifact-template";

/**
 * `text` without the lines that are only a leaked leaf directive; the same string when there is none. Fenced and indented
 * code, prose and `::artifact-template{...}` stay as they are. While `streaming`, a last line that may still become a leaked
 * directive is left out too.
 */
export function stripLeafDirectives(text: string, streaming = false): string {
  if (!text.includes("::") && !(streaming && text.endsWith(":"))) return text;
  const lines = text.split("\n");
  let fence: string | null = null;
  const kept = lines.filter((raw, index) => {
    const line = raw.replace(/\r+$/, "");
    const mark = FENCE.exec(line);
    if (fence !== null) {
      if (mark?.[1]?.startsWith(fence) && mark[2]?.trim() === "") fence = null;
      return true;
    }
    if (mark?.[1]) {
      fence = mark[1];
      return true;
    }
    const whole = DIRECTIVE.exec(line.trimEnd());
    if (whole) return whole[1] === SUPPORTED;
    if (!streaming || index !== lines.length - 1) return true;
    const started = PENDING.exec(line);
    return started === null || (started[1] === SUPPORTED && line.includes("{"));
  });
  if (kept.length === lines.length) return text;
  // The break before a last line stays, as the line before it wrote it.
  const cutLast = kept.length > 0 && kept.at(-1) !== lines.at(-1);
  return kept.join("\n") + (cutLast ? "\n" : "");
}
