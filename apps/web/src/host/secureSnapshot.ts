// Keep the existing synchronous first read and idle/debounced write. Only the endpoint's
// credential can open the snapshot. The public scope digest is not the encryption key.
import { chacha20poly1305 } from "@noble/ciphers/chacha.js";
import { concatBytes } from "@noble/ciphers/utils.js";
import { sha256 } from "@noble/hashes/sha2.js";
import type { StoragePort } from "@goat2/client";

// The encryption port belongs to the client. Late writes must never follow the
// current window's active account to a different storage namespace.
export const ownerStores = new WeakMap<object, StoragePort>();
/** The same owner's store before the last host restart, for a popout that closed before it took its own list over. */
export const priorOwnerStores = new WeakMap<object, { readonly storageScope: string; readonly store: StoragePort }>();

export function snapshotStorage(scope: string, credential: string): StoragePort {
  const key = sha256(new TextEncoder().encode(JSON.stringify(["goat2-snapshot", scope, credential])));
  return {
    getItem(name) {
      const raw = localStorage.getItem(name);
      if (raw === null || name === `goat2.cards.v2.${scope}.refused`) return raw;
      const bytes = Uint8Array.from(atob(raw), (c) => c.charCodeAt(0));
      const cipher = chacha20poly1305(key, bytes.subarray(0, 12), new TextEncoder().encode(name));
      return new TextDecoder().decode(cipher.decrypt(bytes.subarray(12)));
    },
    setItem(name, text) {
      if (name === `goat2.cards.v2.${scope}.refused`) return localStorage.setItem(name, text);
      const nonce = crypto.getRandomValues(new Uint8Array(12));
      const encrypted = chacha20poly1305(key, nonce, new TextEncoder().encode(name)).encrypt(new TextEncoder().encode(text));
      const bytes = concatBytes(nonce, encrypted);
      const chunks: string[] = [];
      for (let i = 0; i < bytes.length; i += 8192) chunks.push(String.fromCharCode(...bytes.subarray(i, i + 8192)));
      localStorage.setItem(name, btoa(chunks.join("")));
    },
    removeItem: (name) => localStorage.removeItem(name),
  };
}
