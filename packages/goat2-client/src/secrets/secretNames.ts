/** Rules for the names of keys that a person typed or pasted. */
import { isKeyShaped } from "./secretPaste.ts";

const MAX_NAME_LENGTH = 128;

/** The agent reads names, so a key pasted as the name is refused. */
export function isValidPendingKeyName(name: string): boolean {
  if (name.length === 0 || name.length > MAX_NAME_LENGTH || name === "." || name === "..") return false;
  for (let index = 0; index < name.length; index += 1) {
    const code = name.charCodeAt(index);
    if (code <= 32 || code === 127) return false;
    const char = name.charAt(index);
    if (char === "]" || char === "[" || char === "/" || char === "\\" || char === "=") return false;
  }
  return !isKeyShaped(name);
}

/** Gives each name once. The counter per base keeps a paste with thousands of equal names linear. */
export function createNameAllocator(taken: Iterable<string>): (base: string) => string {
  const used = new Set(taken);
  const nextSuffix = new Map<string, number>();
  return (base) => {
    let name = base;
    let suffix = nextSuffix.get(base) ?? 2;
    while (used.has(name)) {
      name = base + "_" + suffix;
      suffix += 1;
    }
    nextSuffix.set(base, suffix);
    used.add(name);
    return name;
  };
}
