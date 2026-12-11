// Unified role selector parser and matcher (aligned with prelude.js getByRole):
// supports case-insensitive NFC-normalized substring default, exact (`s`/`exact`), and linear-safe `/pattern/flags` RegExp.
import type { Observation, ObservedElement } from "../preview/automation/Observation.ts";

interface ParsedRoleSelector {
  readonly role: string;
  readonly name?: string;
  readonly exact?: boolean;
  readonly regex?: { readonly source: string; readonly flags: string };
}

const MAX_REGEX_SOURCE_LEN = 256;
const MAX_REGEX_QUANTIFIER_BOUND = 64;
const MAX_CANDIDATE_MATCH_CHARS = 1024;

const normRoleText = (s: string): string => s.normalize("NFC").replace(/\s+/g, " ").trim();

/**
 * Rejects regex patterns prone to catastrophic backtracking (nested quantifiers, quantified alternations,
 * backreferences, lookarounds, and excessive repetition bounds) in O(N) time before constructing RegExp.
 */
function isSafeRegexSource(source: string): boolean {
  if (source.length === 0 || source.length > MAX_REGEX_SOURCE_LEN) return false;
  let inClass = false;
  let prevWasQuantifier = false;
  // Each open group tracks whether it contains any quantifier or alternation.
  const groupStack: Array<{ hasQuantifierOrAlt: boolean }> = [];
  let lastClosedGroupHadRisk = false;
  let lastWasGroupClose = false;

  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    if (ch === "\\") {
      const next = source[i + 1];
      if (next === undefined) return false;
      // Reject numeric backreferences (\1..\9) and named backreferences (\k<...>).
      if (!inClass && ((next >= "1" && next <= "9") || next === "k")) return false;
      i += 1;
      prevWasQuantifier = false;
      lastWasGroupClose = false;
      lastClosedGroupHadRisk = false;
      continue;
    }
    if (inClass) {
      if (ch === "]") inClass = false;
      continue;
    }
    if (ch === "[") {
      inClass = true;
      prevWasQuantifier = false;
      lastWasGroupClose = false;
      lastClosedGroupHadRisk = false;
      continue;
    }
    if (ch === "(") {
      if (source[i + 1] === "?") {
        const marker = source[i + 2];
        // Reject lookahead/lookbehind assertions (`(?=`, `(?!`, `(?<=`, `(?<!`).
        if (marker === "=" || marker === "!" || marker === "<") {
          const after = source[i + 3];
          if (marker !== "<" || after === "=" || after === "!") return false;
        }
      }
      groupStack.push({ hasQuantifierOrAlt: false });
      prevWasQuantifier = false;
      lastWasGroupClose = false;
      lastClosedGroupHadRisk = false;
      continue;
    }
    if (ch === ")") {
      const top = groupStack.pop();
      if (!top) return false;
      if (top.hasQuantifierOrAlt && groupStack.length > 0) {
        const parent = groupStack[groupStack.length - 1];
        if (parent) parent.hasQuantifierOrAlt = true;
      }
      lastWasGroupClose = true;
      lastClosedGroupHadRisk = top.hasQuantifierOrAlt;
      prevWasQuantifier = false;
      continue;
    }
    if (ch === "|") {
      const top = groupStack[groupStack.length - 1];
      if (top) top.hasQuantifierOrAlt = true;
      prevWasQuantifier = false;
      lastWasGroupClose = false;
      lastClosedGroupHadRisk = false;
      continue;
    }
    if (ch === "*" || ch === "+" || ch === "?" || ch === "{") {
      let isLazyQuestion = false;
      if (ch === "?" && prevWasQuantifier) {
        isLazyQuestion = true;
      } else if (prevWasQuantifier) {
        return false;
      }
      if (ch === "{") {
        const close = source.indexOf("}", i + 1);
        if (close === -1) return false;
        const body = source.slice(i + 1, close);
        const m = /^(\d+)(?:,(\d*))?$/.exec(body);
        if (!m) return false;
        const min = Number(m[1]);
        const max = m[2] === undefined ? min : m[2] === "" ? Infinity : Number(m[2]);
        if (min > MAX_REGEX_QUANTIFIER_BOUND || (Number.isFinite(max) && max > MAX_REGEX_QUANTIFIER_BOUND)) {
          return false;
        }
        i = close;
      }
      if (!isLazyQuestion) {
        if (lastWasGroupClose && lastClosedGroupHadRisk) return false;
        const top = groupStack[groupStack.length - 1];
        if (top) top.hasQuantifierOrAlt = true;
        prevWasQuantifier = true;
      } else {
        prevWasQuantifier = false;
      }
      lastWasGroupClose = false;
      lastClosedGroupHadRisk = false;
      continue;
    }
    prevWasQuantifier = false;
    lastWasGroupClose = false;
    lastClosedGroupHadRisk = false;
  }
  return !inClass && groupStack.length === 0;
}

export function parseRoleSelector(selector: string): ParsedRoleSelector | null {
  const trimmed = selector.trim();
  const reMatch = /^role=([a-zA-Z0-9_-]+)\[name=\/(.{1,256})\/([imsu]*)\]$/.exec(trimmed);
  if (reMatch) {
    const role = reMatch[1]?.toLowerCase();
    const source = reMatch[2];
    const flags = reMatch[3] ?? "";
    if (!role || !source || !isSafeRegexSource(source)) return null;
    try {
      new RegExp(source, flags);
    } catch {
      return null;
    }
    return { role, regex: { source, flags } };
  }
  const match = /^role=([a-zA-Z0-9_-]+)(?:\[name=("(?:[^"\\]|\\.)*")(?:\s+(s|i|exact))?\])?$/.exec(trimmed);
  if (!match) return null;
  const role = match[1]?.toLowerCase();
  if (!role) return null;
  if (match[2] === undefined) return { role };
  try {
    const name = JSON.parse(match[2]) as unknown;
    const mode = match[3];
    return typeof name === "string" ? { role, name, exact: mode === "s" || mode === "exact" } : null;
  } catch {
    return null;
  }
}

export function findByRoleSelector(obs: Observation, parsed: ParsedRoleSelector): ObservedElement | null {
  const re = parsed.regex && isSafeRegexSource(parsed.regex.source) ? new RegExp(parsed.regex.source, parsed.regex.flags) : null;
  const needle = parsed.name !== undefined ? normRoleText(parsed.name) : undefined;
  const matches = (raw: string | undefined): boolean => {
    if (raw === undefined) return false;
    const got = normRoleText(raw);
    if (re) return re.test(got.slice(0, MAX_CANDIDATE_MATCH_CHARS));
    if (needle === undefined) return true;
    return parsed.exact === true ? got === needle : got.toLowerCase().includes(needle.toLowerCase());
  };
  return (
    obs.elements.find(
      (el) =>
        el.role.toLowerCase() === parsed.role &&
        ((parsed.name === undefined && re === null) || matches(el.name) || matches(el.text)),
    ) ?? null
  );
}
