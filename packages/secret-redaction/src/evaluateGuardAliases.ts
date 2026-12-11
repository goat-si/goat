// Fixpoint sensitive-host alias & container flow analyzer shared by evaluateGuard.ts.

import type { EvalTok } from "./evaluateGuardTokenizer.ts";

export const GLOBAL_HOSTS: ReadonlySet<string> = new Set(["window", "self", "globalThis", "top", "parent", "frames"]);
export const DOC_PROTOTYPE_TARGETS: ReadonlySet<string> = new Set(["document", "Document", "HTMLDocument"]);
export const SENSITIVE_PROTO_TARGETS: ReadonlySet<string> = new Set([
  "document",
  "Document",
  "HTMLDocument",
  "Storage",
  "Navigator",
  "Performance",
]);
export const GET_PROTOTYPE_OF_METHODS: ReadonlySet<string> = new Set(["getPrototypeOf"]);

export type HostKind = "doc" | "global" | "nav" | "perf";

export interface SensitiveAliases {
  readonly doc: Set<string>;
  readonly global: Set<string>;
  readonly nav: Set<string>;
  readonly perf: Set<string>;
  readonly docProps: Set<string>;
  readonly globalProps: Set<string>;
  readonly navProps: Set<string>;
  readonly perfProps: Set<string>;
  readonly docFns: Set<string>;
  readonly globalFns: Set<string>;
  readonly navFns: Set<string>;
  readonly perfFns: Set<string>;
}

export function isDot(tok: EvalTok | undefined): boolean {
  return tok?.kind === "dot" || tok?.kind === "optDot";
}

export function skipOptDot(tokens: ReadonlyArray<EvalTok>, pos: number): number {
  return tokens[pos]?.kind === "optDot" ? pos + 1 : pos;
}

export function isIdent(tok: EvalTok | undefined, name: string): boolean {
  return tok?.kind === "ident" && tok.value === name;
}

export function isStr(tok: EvalTok | undefined, value: string): boolean {
  return tok?.kind === "str" && tok.value === value;
}

export function findMatchingDelimEnd(
  tokens: ReadonlyArray<EvalTok>,
  openPos: number,
  openKind: "lParen" | "lBracket" | "lBrace",
  closeKind: "rParen" | "rBracket" | "rBrace",
): number {
  if (tokens[openPos]?.kind !== openKind) return -1;
  let depth = 0;
  for (let i = openPos; i < tokens.length; i += 1) {
    const kind = tokens[i]?.kind;
    if (kind === openKind) depth += 1;
    else if (kind === closeKind) {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

export function findMatchingParenEnd(tokens: ReadonlyArray<EvalTok>, openParen: number): number {
  return findMatchingDelimEnd(tokens, openParen, "lParen", "rParen");
}

export function findMatchingBracketEnd(tokens: ReadonlyArray<EvalTok>, openBracket: number): number {
  return findMatchingDelimEnd(tokens, openBracket, "lBracket", "rBracket");
}

export function splitTopLevelArgs(
  tokens: ReadonlyArray<EvalTok>,
  openParen: number,
): ReadonlyArray<{ readonly start: number; readonly end: number }> | null {
  const close = findMatchingParenEnd(tokens, openParen);
  if (close === -1) return null;
  const args: Array<{ readonly start: number; readonly end: number }> = [];
  let depth = 0;
  let segStart = openParen + 1;
  for (let i = openParen + 1; i < close - 1; i += 1) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") depth = Math.max(0, depth - 1);
    else if (k === "comma" && depth === 0) {
      args.push({ start: segStart, end: i });
      segStart = i + 1;
    }
  }
  if (segStart < close - 1) args.push({ start: segStart, end: close - 1 });
  return args;
}

export function matchSimpleMemberName(
  tokens: ReadonlyArray<EvalTok>,
  pos: number,
): { readonly name: string; readonly next: number } | null {
  if (isDot(tokens[pos])) {
    const m = tokens[pos + 1];
    if (m?.kind === "ident") return { name: m.value, next: pos + 2 };
    return null;
  }
  const p = skipOptDot(tokens, pos);
  if (tokens[p]?.kind === "lBracket" && tokens[p + 1]?.kind === "str" && tokens[p + 2]?.kind === "rBracket") {
    return { name: (tokens[p + 1] as { readonly kind: "str"; readonly value: string }).value, next: p + 3 };
  }
  return null;
}

export function matchMethodAfter(tokens: ReadonlyArray<EvalTok>, pos: number, names: ReadonlySet<string>): number {
  const m = matchSimpleMemberName(tokens, pos);
  return m && names.has(m.name) ? m.next : -1;
}

export function sliceMentionsAnyIdent(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  targets: ReadonlySet<string>,
): boolean {
  for (let i = start; i < end; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "ident" && targets.has(tok.value)) return true;
  }
  return false;
}

export function sliceMentionsSensitiveTarget(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): boolean {
  for (let i = start; i < end; i += 1) {
    const tok = tokens[i];
    if (tok?.kind !== "ident") continue;
    if (
      SENSITIVE_PROTO_TARGETS.has(tok.value) ||
      aliases.doc.has(tok.value) ||
      aliases.global.has(tok.value) ||
      aliases.nav.has(tok.value) ||
      aliases.perf.has(tok.value) ||
      aliases.docProps.has(tok.value) ||
      aliases.globalProps.has(tok.value) ||
      aliases.navProps.has(tok.value) ||
      aliases.perfProps.has(tok.value) ||
      aliases.docFns.has(tok.value) ||
      aliases.globalFns.has(tok.value) ||
      aliases.navFns.has(tok.value) ||
      aliases.perfFns.has(tok.value)
    ) {
      return true;
    }
  }
  return false;
}

export function findExprEnd(tokens: ReadonlyArray<EvalTok>, start: number): number {
  let depth = 0;
  let i = start;
  while (i < tokens.length) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") {
      if (depth === 0) break;
      depth -= 1;
    } else if (depth === 0 && (k === "comma" || k === "other" || k === "colon" || k === "eq" || k === "arrow")) {
      break;
    }
    i += 1;
  }
  return i;
}

export function classifyHostExpr(
  tokens: ReadonlyArray<EvalTok>,
  start: number,
  end: number,
  aliases: SensitiveAliases,
): HostKind | null {
  let pos = start;
  while (pos < end && tokens[pos]?.kind === "lParen") {
    const close = findMatchingParenEnd(tokens, pos);
    if (close !== -1 && close === end) {
      pos += 1;
      end -= 1;
      continue;
    }
    break;
  }
  if (pos >= end) return null;
  let depth = 0;
  let lastComma = -1;
  for (let i = pos; i < end; i += 1) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") depth = Math.max(0, depth - 1);
    else if (k === "comma" && depth === 0) lastComma = i;
  }
  if (lastComma !== -1) return classifyHostExpr(tokens, lastComma + 1, end, aliases);

  const first = tokens[pos];
  let kind: HostKind | null = null;
  let cur = pos;
  if (first?.kind === "ident") {
    if (aliases.doc.has(first.value)) {
      kind = "doc";
      cur = pos + 1;
    } else if (aliases.global.has(first.value)) {
      kind = "global";
      cur = pos + 1;
    } else if (aliases.nav.has(first.value)) {
      kind = "nav";
      cur = pos + 1;
    } else if (aliases.perf.has(first.value)) {
      kind = "perf";
      cur = pos + 1;
    } else if (tokens[pos + 1]?.kind === "lParen") {
      const fnKind: HostKind | null = aliases.docFns.has(first.value)
        ? "doc"
        : aliases.globalFns.has(first.value)
          ? "global"
          : aliases.navFns.has(first.value)
            ? "nav"
            : aliases.perfFns.has(first.value)
              ? "perf"
              : null;
      if (fnKind !== null) {
        const close = findMatchingParenEnd(tokens, pos + 1);
        if (close !== -1 && close <= end) {
          kind = fnKind;
          cur = close;
        }
      }
    } else if (first.value === "Document" || first.value === "HTMLDocument") {
      const m = matchSimpleMemberName(tokens, pos + 1);
      if (m?.name === "prototype") {
        kind = "doc";
        cur = m.next;
      }
    } else if (first.value === "Navigator") {
      const m = matchSimpleMemberName(tokens, pos + 1);
      if (m?.name === "prototype") {
        kind = "nav";
        cur = m.next;
      }
    } else if (first.value === "Performance") {
      const m = matchSimpleMemberName(tokens, pos + 1);
      if (m?.name === "prototype") {
        kind = "perf";
        cur = m.next;
      }
    } else if (first.value === "Object" || first.value === "Reflect") {
      const protoParen = matchMethodAfter(tokens, pos + 1, GET_PROTOTYPE_OF_METHODS);
      if (protoParen !== -1) {
        const close = findMatchingParenEnd(tokens, protoParen);
        if (close !== -1 && close <= end) {
          const inner = classifyHostExpr(tokens, protoParen + 1, close - 1, aliases);
          if (inner !== null) {
            kind = inner;
            cur = close;
          } else if (sliceMentionsAnyIdent(tokens, protoParen + 1, close - 1, DOC_PROTOTYPE_TARGETS)) {
            kind = "doc";
            cur = close;
          }
        }
      }
    }
  }
  if (kind !== null) {
    while (cur < end) {
      const m = matchSimpleMemberName(tokens, cur);
      if (!m) return null;
      if (m.name === "__proto__") cur = m.next;
      else if (kind === "global" && m.name === "document") { kind = "doc"; cur = m.next; }
      else if (kind === "global" && m.name === "navigator") { kind = "nav"; cur = m.next; }
      else if (kind === "global" && m.name === "performance") { kind = "perf"; cur = m.next; }
      else if (kind === "global" && GLOBAL_HOSTS.has(m.name)) cur = m.next;
      else if (aliases.docProps.has(m.name)) { kind = "doc"; cur = m.next; }
      else if (aliases.globalProps.has(m.name)) { kind = "global"; cur = m.next; }
      else if (aliases.navProps.has(m.name)) { kind = "nav"; cur = m.next; }
      else if (aliases.perfProps.has(m.name)) { kind = "perf"; cur = m.next; }
      else return null;
    }
    return kind;
  }
  if (end >= pos + 2 && isDot(tokens[end - 2]) && tokens[end - 1]?.kind === "ident") {
    const tail = (tokens[end - 1] as { readonly kind: "ident"; readonly value: string }).value;
    if (aliases.docProps.has(tail)) return "doc";
    if (aliases.globalProps.has(tail)) return "global";
    if (aliases.navProps.has(tail)) return "nav";
    if (aliases.perfProps.has(tail)) return "perf";
  }
  return null;
}

function addAlias(aliases: SensitiveAliases, kind: HostKind, name: string, asProp: boolean): boolean {
  const target = asProp
    ? kind === "doc" ? aliases.docProps : kind === "global" ? aliases.globalProps : kind === "nav" ? aliases.navProps : aliases.perfProps
    : kind === "doc" ? aliases.doc : kind === "global" ? aliases.global : kind === "nav" ? aliases.nav : aliases.perf;
  if (target.has(name)) return false;
  target.add(name);
  return true;
}

function addFnAlias(aliases: SensitiveAliases, kind: HostKind, name: string): boolean {
  const target = kind === "doc" ? aliases.docFns : kind === "global" ? aliases.globalFns : kind === "nav" ? aliases.navFns : aliases.perfFns;
  if (target.has(name)) return false;
  target.add(name);
  return true;
}

function collectParamIdents(tokens: ReadonlyArray<EvalTok>): ReadonlyArray<string> {
  const params: string[] = [];
  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    if (tok?.kind === "arrow") {
      if (i > 0 && tokens[i - 1]?.kind === "ident") {
        params.push((tokens[i - 1] as { readonly kind: "ident"; readonly value: string }).value);
      } else if (i > 0 && tokens[i - 1]?.kind === "rParen") {
        let depth = 1;
        let j = i - 2;
        while (j >= 0 && depth > 0) {
          if (tokens[j]?.kind === "rParen") depth += 1;
          else if (tokens[j]?.kind === "lParen") depth -= 1;
          else if (depth === 1 && tokens[j]?.kind === "ident") {
            params.push((tokens[j] as { readonly kind: "ident"; readonly value: string }).value);
          }
          j -= 1;
        }
      }
    } else if (isIdent(tok, "function")) {
      const pStart = tokens[i + 1]?.kind === "lParen" ? i + 1 : tokens[i + 2]?.kind === "lParen" ? i + 2 : -1;
      if (pStart !== -1) {
        const pEnd = findMatchingParenEnd(tokens, pStart);
        if (pEnd !== -1) {
          for (let j = pStart + 1; j < pEnd - 1; j += 1) {
            if (tokens[j]?.kind === "ident") params.push((tokens[j] as { readonly kind: "ident"; readonly value: string }).value);
          }
        }
      }
    }
  }
  return params;
}

function classifyArrayLiteralHost(tokens: ReadonlyArray<EvalTok>, openBracket: number, aliases: SensitiveAliases): HostKind | null {
  const close = findMatchingBracketEnd(tokens, openBracket);
  if (close === -1) return null;
  let depth = 0;
  let segStart = openBracket + 1;
  for (let i = openBracket + 1; i < close - 1; i += 1) {
    const k = tokens[i]?.kind;
    if (k === "lParen" || k === "lBracket" || k === "lBrace") depth += 1;
    else if (k === "rParen" || k === "rBracket" || k === "rBrace") depth = Math.max(0, depth - 1);
    else if (k === "comma" && depth === 0) {
      const kind = classifyHostExpr(tokens, segStart, i, aliases);
      if (kind !== null) return kind;
      segStart = i + 1;
    }
  }
  return segStart < close - 1 ? classifyHostExpr(tokens, segStart, close - 1, aliases) : null;
}

function classifyBodyReturnHost(tokens: ReadonlyArray<EvalTok>, start: number, end: number, aliases: SensitiveAliases): HostKind | null {
  for (let i = start; i < end; i += 1) {
    if (isIdent(tokens[i], "return")) {
      const rEnd = Math.min(end, findExprEnd(tokens, i + 1));
      const kind = classifyHostExpr(tokens, i + 1, rEnd, aliases);
      if (kind !== null) return kind;
    }
  }
  return null;
}

export function collectSensitiveAliases(tokens: ReadonlyArray<EvalTok>): SensitiveAliases {
  const aliases: SensitiveAliases = {
    doc: new Set(["document"]),
    global: new Set(GLOBAL_HOSTS),
    nav: new Set(["navigator"]),
    perf: new Set(["performance"]),
    docProps: new Set(["ownerDocument", "contentDocument"]),
    globalProps: new Set(["contentWindow", "defaultView", "opener"]),
    navProps: new Set(),
    perfProps: new Set(),
    docFns: new Set(),
    globalFns: new Set(),
    navFns: new Set(),
    perfFns: new Set(),
  };
  const fnParams = collectParamIdents(tokens);
  const maxPasses = Math.min(Math.max(tokens.length, 6), 128);

  for (let pass = 0; pass < maxPasses; pass += 1) {
    let changed = false;
    for (let i = 0; i < tokens.length; i += 1) {
      const tok = tokens[i] as EvalTok;
      if (tok.kind === "eq" && i > 0 && tokens[i - 1]?.kind === "ident") {
        const lhsName = (tokens[i - 1] as { readonly kind: "ident"; readonly value: string }).value;
        const asProp = i >= 2 && isDot(tokens[i - 2]);
        const rhsEnd = findExprEnd(tokens, i + 1);
        const kind =
          classifyHostExpr(tokens, i + 1, rhsEnd, aliases) ??
          (tokens[i + 1]?.kind === "lBracket" ? classifyArrayLiteralHost(tokens, i + 1, aliases) : null);
        if (kind !== null && addAlias(aliases, kind, lhsName, asProp)) changed = true;
        if (!asProp) {
          let arrowPos = -1;
          if (tokens[i + 1]?.kind === "ident" && tokens[i + 2]?.kind === "arrow") arrowPos = i + 2;
          else if (tokens[i + 1]?.kind === "lParen") {
            const pEnd = findMatchingParenEnd(tokens, i + 1);
            if (pEnd !== -1 && tokens[pEnd]?.kind === "arrow") arrowPos = pEnd;
          }
          if (arrowPos !== -1) {
            let retKind: HostKind | null = null;
            if (tokens[arrowPos + 1]?.kind === "lBrace") {
              const bEnd = findMatchingDelimEnd(tokens, arrowPos + 1, "lBrace", "rBrace");
              if (bEnd !== -1) retKind = classifyBodyReturnHost(tokens, arrowPos + 2, bEnd - 1, aliases);
            } else {
              retKind = classifyHostExpr(tokens, arrowPos + 1, findExprEnd(tokens, arrowPos + 1), aliases);
            }
            if (retKind !== null && addFnAlias(aliases, retKind, lhsName)) changed = true;
          } else if (isIdent(tokens[i + 1], "function")) {
            const pStart = tokens[i + 2]?.kind === "lParen" ? i + 2 : tokens[i + 3]?.kind === "lParen" ? i + 3 : -1;
            const pEnd = pStart !== -1 ? findMatchingParenEnd(tokens, pStart) : -1;
            if (pEnd !== -1 && tokens[pEnd]?.kind === "lBrace") {
              const bEnd = findMatchingDelimEnd(tokens, pEnd, "lBrace", "rBrace");
              if (bEnd !== -1) {
                const retKind = classifyBodyReturnHost(tokens, pEnd + 1, bEnd - 1, aliases);
                if (retKind !== null && addFnAlias(aliases, retKind, lhsName)) changed = true;
              }
            }
          }
        }
      }
      if (isIdent(tok, "function") && tokens[i + 1]?.kind === "ident" && tokens[i + 2]?.kind === "lParen") {
        const fnName = (tokens[i + 1] as { readonly kind: "ident"; readonly value: string }).value;
        const pEnd = findMatchingParenEnd(tokens, i + 2);
        if (pEnd !== -1 && tokens[pEnd]?.kind === "lBrace") {
          const bEnd = findMatchingDelimEnd(tokens, pEnd, "lBrace", "rBrace");
          if (bEnd !== -1) {
            const retKind = classifyBodyReturnHost(tokens, pEnd + 1, bEnd - 1, aliases);
            if (retKind !== null && addFnAlias(aliases, retKind, fnName)) changed = true;
          }
        }
      }
      if (
        tok.kind === "ident" &&
        tok.value !== "Reflect" &&
        tok.value !== "Object" &&
        isDot(tokens[i + 1]) &&
        (isIdent(tokens[i + 2], "push") || isIdent(tokens[i + 2], "set") || isIdent(tokens[i + 2], "unshift")) &&
        tokens[i + 3]?.kind === "lParen"
      ) {
        const args = splitTopLevelArgs(tokens, i + 3);
        if (args) {
          for (const arg of args) {
            const kind = classifyHostExpr(tokens, arg.start, arg.end, aliases);
            if (kind !== null && addAlias(aliases, kind, tok.value, false)) changed = true;
          }
        }
      }
      if (tok.kind === "colon" && i > 0 && (tokens[i - 1]?.kind === "ident" || tokens[i - 1]?.kind === "str")) {
        const propName = (tokens[i - 1] as { readonly kind: "ident" | "str"; readonly value: string }).value;
        const kind = classifyHostExpr(tokens, i + 1, findExprEnd(tokens, i + 1), aliases);
        if (kind !== null && addAlias(aliases, kind, propName, true)) changed = true;
      }
      if (tok.kind === "lBracket") {
        const bEnd = findMatchingBracketEnd(tokens, i);
        if (bEnd !== -1 && tokens[bEnd]?.kind === "eq" && tokens[bEnd + 1]?.kind === "lBracket") {
          const rhsKind = classifyArrayLiteralHost(tokens, bEnd + 1, aliases);
          if (rhsKind !== null) {
            for (let j = i + 1; j < bEnd - 1; j += 1) {
              if (tokens[j]?.kind === "ident" && addAlias(aliases, rhsKind, (tokens[j] as { readonly kind: "ident"; readonly value: string }).value, false)) {
                changed = true;
              }
            }
          }
        }
      }
      if (tok.kind === "lBrace") {
        const braceEnd = findMatchingDelimEnd(tokens, i, "lBrace", "rBrace");
        if (braceEnd !== -1 && tokens[braceEnd]?.kind === "eq") {
          const rhsKind = classifyHostExpr(tokens, braceEnd + 1, findExprEnd(tokens, braceEnd + 1), aliases);
          if (rhsKind === "global") {
            for (let j = i + 1; j < braceEnd - 1; j += 1) {
              const keyTok = tokens[j];
              if (keyTok?.kind !== "ident" && keyTok?.kind !== "str") continue;
              const targetKind: HostKind | null =
                keyTok.value === "document" ? "doc" : keyTok.value === "navigator" ? "nav" : keyTok.value === "performance" ? "perf" : GLOBAL_HOSTS.has(keyTok.value) ? "global" : null;
              if (targetKind !== null && tokens[j + 1]?.kind === "colon" && tokens[j + 2]?.kind === "ident") {
                if (addAlias(aliases, targetKind, (tokens[j + 2] as { readonly kind: "ident"; readonly value: string }).value, false)) changed = true;
              }
            }
          }
        }
      }
      if (tok.kind === "lParen" && fnParams.length > 0) {
        const args = splitTopLevelArgs(tokens, i);
        if (args) {
          for (const arg of args) {
            const kind = classifyHostExpr(tokens, arg.start, arg.end, aliases);
            if (kind !== null) {
              for (const p of fnParams) if (addAlias(aliases, kind, p, false)) changed = true;
            }
          }
        }
      }
    }
    if (!changed) break;
  }
  return aliases;
}
