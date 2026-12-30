// Host objects read as members of values the alias analysis does not know, such as `frame.contentWindow.document`. Mirrors
// is_host_member in crates/goat2-host-screen/src/screen/tabs/cookie_guard/host_access.rs.
import { endsValue, GLOBAL_HOSTS, isDot, isSpread, type SensitiveAliases } from "./evaluateGuardAliases.ts";
import type { EvalTok } from "./evaluateGuardTokenizer.ts";

/**
 * The member named at i (`.name` or `['name']`): its name, the position after it and the last token of what it is read from.
 * A number indexes the frames of a window, which are windows.
 */
export function memberAt(tokens: ReadonlyArray<EvalTok>, i: number): { readonly name: string; readonly next: number; readonly base: number } | null {
  const tok = tokens[i];
  if (tok?.kind === "ident") return isDot(tokens[i - 1]) && !isSpread(tokens, i) ? { name: tok.value, next: i + 1, base: i - 2 } : null;
  if ((tok?.kind !== "str" && tok?.kind !== "num") || tokens[i - 1]?.kind !== "lBracket" || tokens[i + 1]?.kind !== "rBracket") return null;
  const access = tokens[i - 2]?.kind === "optDot" ? i - 2 : i - 1;
  return (endsValue(tokens, access) || tokens[access - 1]?.kind === "rBrace") ? { name: tok.kind === "str" ? tok.value : "frames", next: i + 2, base: access - 1 } : null;
}

/** What a window's own members hold. */
export const WINDOW_KEYS: ReadonlySet<string> = new Set(["document", "navigator", "performance"]);
const MAX_WINDOW_HOPS = 32;

/** Whether the member at i is a host object whatever it is read from: `f.contentWindow`, `f.contentWindow.self.document`. */
export function isHostMember(tokens: ReadonlyArray<EvalTok>, i: number, aliases: SensitiveAliases): boolean {
  let at = i;
  for (let hops = 0; hops < MAX_WINDOW_HOPS; hops += 1) {
    const member = memberAt(tokens, at);
    if (member === null) return false;
    if (at === i ? isHostProp(member.name, aliases) : aliases.globalProps.has(member.name)) return true;
    if (!GLOBAL_HOSTS.has(member.name) && !(at === i && WINDOW_KEYS.has(member.name))) return false;
    at = tokens[member.base]?.kind === "rBracket" ? member.base - 1 : member.base;
  }
  return true;
}

/** Whether a member of this name holds a host object whatever it is read from. */
export const isHostProp = (name: string, aliases: SensitiveAliases): boolean =>
  aliases.docProps.has(name) || aliases.globalProps.has(name) || aliases.navProps.has(name) || aliases.perfProps.has(name);
