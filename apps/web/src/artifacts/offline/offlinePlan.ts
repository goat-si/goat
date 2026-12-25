// The offline cache's arithmetic (docs/design/artifacts-p2-p4.md section 4.1), apart from any storage: what a copy costs,
// and which copies make room for a new one. The same entries and the same order of use always give the same answer.

/** Bytes every saved copy together may take, text and metadata. */
export const OFFLINE_CAP_BYTES = 64 * 1024 * 1024;
/** A copy is dropped this long after it was saved. */
export const OFFLINE_MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;

/** What a saved copy is, without its text. */
export interface OfflineMeta {
  /** owner, node and artifact: one copy per artifact, its newest version read here. */
  readonly key: string;
  readonly owner: string;
  readonly nodeId: string;
  readonly machineName: string;
  readonly artifactId: string;
  readonly version: number;
  readonly contentSha256: string;
  readonly title: string;
  readonly kind: string;
  readonly savedAtMs: number;
}

export interface OfflineEntry extends OfflineMeta {
  /** Bytes of the text and of this metadata, both as UTF-8. */
  readonly bytes: number;
  /** Rises with every use; the lowest one goes first. */
  readonly use: number;
  /** When its machine last said that this is still the latest version. */
  readonly checkedAtMs: number;
}

const encoder = new TextEncoder();

export function utf8(text: string): Uint8Array<ArrayBuffer> {
  return encoder.encode(text);
}

export function copyBytes(meta: OfflineMeta, textBytes: number): number {
  return textBytes + utf8(JSON.stringify(meta)).length;
}

export function expired(entry: OfflineEntry, nowMs: number): boolean {
  return nowMs - entry.savedAtMs >= OFFLINE_MAX_AGE_MS;
}

/** Least recently used first, then by key, so equal uses still have one order. */
export function evictionOrder(a: OfflineEntry, b: OfflineEntry): number {
  return a.use - b.use || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0);
}

/**
 * The keys that go so that `incoming` fits under `cap`, or null when it alone is over it. Expired copies always go. The
 * copy `incoming` replaces is not counted and not named.
 */
export function planPut(entries: readonly OfflineEntry[], incoming: { readonly key: string; readonly bytes: number }, nowMs: number, cap = OFFLINE_CAP_BYTES): readonly string[] | null {
  if (incoming.bytes > cap) return null;
  const others = entries.filter((entry) => entry.key !== incoming.key);
  const gone = others.filter((entry) => expired(entry, nowMs)).map((entry) => entry.key);
  const kept = others.filter((entry) => !expired(entry, nowMs)).sort(evictionOrder);
  let total = incoming.bytes + kept.reduce((sum, entry) => sum + entry.bytes, 0);
  for (const entry of kept) {
    if (total <= cap) break;
    gone.push(entry.key);
    total -= entry.bytes;
  }
  return gone;
}
