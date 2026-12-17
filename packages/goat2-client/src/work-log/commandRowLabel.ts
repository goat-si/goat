import { commandDisplayText, withVisibleControlCharacters } from "./commandLabel.ts";
import {
  commandWithoutLeadingShellComments,
  splitFirstShellCommand,
  tokenizeShellCommand,
  withoutShellLineContinuations,
} from "./commandParsing.ts";

export interface ParsedCommandRowLabel {
  /** Scannable single-line command text with shell wrappers, leading `set` guards, and leading `cd` stripped. */
  readonly command: string;
  /** Static target directory extracted from a leading `cd <dir> &&` (or `;` / newline), or null. */
  readonly directory: string | null;
}

const MAX_WRAPPER_UNWRAP_DEPTH = 4;
const MAX_LEADING_GUARD_SEGMENTS = 16;

function unwrapShellWrappers(command: string): string {
  let current = command.trim();
  for (let depth = 0; depth < MAX_WRAPPER_UNWRAP_DEPTH; depth += 1) {
    const next = commandDisplayText(current).trim();
    if (!next || next === current) break;
    current = next;
  }
  return current;
}

function isSetOptionGuard(tokens: ReadonlyArray<string>): boolean {
  const head = tokens[0];
  if (head === "setopt") {
    return (
      tokens.length >= 2 &&
      tokens.slice(1).every((token) => /^[A-Za-z_][A-Za-z0-9_-]*$/u.test(token))
    );
  }
  if (head !== "set" || tokens.length < 2) return false;
  for (let index = 1; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (!token || token === "--" || token === "-") return false;
    if (token === "-o" || token === "+o") {
      const optionName = tokens[index + 1];
      if (!optionName || !/^[A-Za-z_][A-Za-z0-9_-]*$/u.test(optionName)) return false;
      index += 1;
      continue;
    }
    if (/^[-+][a-zA-Z]*[oO]$/u.test(token)) {
      const optionName = tokens[index + 1];
      if (!optionName || !/^[A-Za-z_][A-Za-z0-9_-]*$/u.test(optionName)) return false;
      index += 1;
      continue;
    }
    if (!/^[-+][a-zA-Z]+$/u.test(token)) return false;
  }
  return true;
}

function extractStaticCdDirectory(
  firstCommand: string,
  tokens: ReadonlyArray<string>,
): string | null {
  if (tokens[0] !== "cd") return null;
  if (/(?:\$\(|\$\{|`|\n|\r)/u.test(firstCommand)) return null;
  let index = 1;
  while (index < tokens.length) {
    const token = tokens[index];
    if (token === undefined) break;
    if (token === "--") {
      index += 1;
      break;
    }
    if (token === "-L" || token === "-P") {
      index += 1;
      continue;
    }
    break;
  }
  if (index !== tokens.length - 1) return null;
  const target = tokens[index]?.trim() ?? "";
  if (
    !target ||
    target === "-" ||
    target.startsWith("-") ||
    /[$`<>|;&*?{}()]/u.test(target)
  ) {
    return null;
  }
  return target;
}

function hasHeredocOperator(segment: string): boolean {
  return /<<-?\s*\S/u.test(segment);
}

function collapseScannableLine(text: string): string {
  return withVisibleControlCharacters(text.replace(/\s+/gu, " ").trim());
}

/**
 * Clean a command string strictly for compact work-log row labels:
 * - Iteratively unwraps balanced shell wrappers (`/bin/zsh -lc "..."`, `/bin/bash -lc "..."`, `pwsh -c ...`)
 *   while preserving broken-quote redacted commands untouched.
 * - Strips leading `set -e` / `set -euo pipefail` / `setopt pipefail` guards when followed by a command.
 * - Moves a leading static `cd <dir> &&` (or `;` / newline) into `{ directory }`.
 */
export function parseCommandRowLabel(command: string): ParsedCommandRowLabel {
  const unwrapped = unwrapShellWrappers(command);
  if (!unwrapped) return { command: "", directory: null };

  let current = unwrapped;
  let directory: string | null = null;

  for (let step = 0; step < MAX_LEADING_GUARD_SEGMENTS; step += 1) {
    const withoutComments = commandWithoutLeadingShellComments(current);
    if (!withoutComments) break;
    const split = splitFirstShellCommand(withoutComments);
    const remaining = split.remainingCommand?.trim() ?? "";
    if (
      !remaining ||
      (split.separator !== "&&" && split.separator !== ";" && split.separator !== "\n")
    ) {
      break;
    }
    if (hasHeredocOperator(split.firstCommand)) break;

    const tokens = tokenizeShellCommand(withoutShellLineContinuations(split.firstCommand));
    if (!tokens || tokens.length === 0) break;

    if (isSetOptionGuard(tokens)) {
      current = remaining;
      continue;
    }
    const cdTarget = extractStaticCdDirectory(split.firstCommand, tokens);
    if (cdTarget !== null) {
      if (
        directory === null ||
        cdTarget.startsWith("/") ||
        cdTarget.startsWith("~") ||
        /^[A-Za-z]:[\\/]/u.test(cdTarget)
      ) {
        directory = cdTarget;
      } else {
        const prevDir: string = directory;
        const base = prevDir === "/" ? "" : prevDir.replace(/\/+$/u, "");
        const rel = cdTarget.replace(/^\.\/+/u, "");
        directory = rel ? `${base}/${rel}` : prevDir;
      }
      current = remaining;
      continue;
    }
    break;
  }

  const cleaned = collapseScannableLine(current);
  if (!cleaned) {
    return { command: collapseScannableLine(unwrapped), directory: null };
  }
  return { command: cleaned, directory };
}
