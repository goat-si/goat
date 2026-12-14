import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";

// The preload and direct Web connections have no stable public host id. A port alone
// can be reused. Never put the credential, endpoint or account name into storage.
const generationKey = "goat2.session-generation.v1";
let blocked = false;
function generation(): string | null {
  if (blocked) return null;
  try { return localStorage.getItem(generationKey) ?? ""; } catch { return null; }
}

export function hostStorageScope(desktop: boolean, url: string | null, credential: string | null): string | null {
  const owner = generation();
  if (!url || !credential || owner === null) return null;
  return bytesToHex(sha256(new TextEncoder().encode(JSON.stringify(["goat2-shell-v2", location.origin, owner, desktop, url, credential]))));
}

const listeners = new Set<() => void>();
export function onAccountBoundary(listener: () => void) {
  listeners.add(listener);
  const changed = (event: StorageEvent) => { if (event.key === generationKey) listener(); };
  window.addEventListener("storage", changed);
  return () => { listeners.delete(listener); window.removeEventListener("storage", changed); };
}

export function invalidateAccount() {
  try { localStorage.setItem(generationKey, crypto.randomUUID()); } catch { blocked = true; }
  for (const listener of [...listeners]) listener();
}
