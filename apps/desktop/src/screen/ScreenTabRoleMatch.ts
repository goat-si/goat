// Unified role selector parser and matcher (aligned with prelude.js getByRole):
// supports case-insensitive NFC-normalized substring default, exact (`s`/`exact`), and `/pattern/flags` RegExp.
import type { Observation, ObservedElement } from "../preview/automation/Observation.ts";

interface ParsedRoleSelector {
  readonly role: string;
  readonly name?: string;
  readonly exact?: boolean;
  readonly regex?: { readonly source: string; readonly flags: string };
}

const normRoleText = (s: string): string => s.normalize("NFC").replace(/\s+/g, " ").trim();

export function parseRoleSelector(selector: string): ParsedRoleSelector | null {
  const trimmed = selector.trim();
  const reMatch = /^role=([a-zA-Z0-9_-]+)\[name=\/(.{1,256})\/([imsu]*)\]$/.exec(trimmed);
  if (reMatch) {
    const role = reMatch[1]?.toLowerCase();
    const source = reMatch[2];
    const flags = reMatch[3] ?? "";
    if (!role || !source) return null;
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
  const re = parsed.regex ? new RegExp(parsed.regex.source, parsed.regex.flags) : null;
  const needle = parsed.name !== undefined ? normRoleText(parsed.name) : undefined;
  const matches = (raw: string | undefined): boolean => {
    if (raw === undefined) return false;
    const got = normRoleText(raw);
    if (re) return re.test(got);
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
