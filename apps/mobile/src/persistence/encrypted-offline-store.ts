/**
 * Durable storage for one host's offline outbox (Part 9 P9-2).
 *
 * The native outbox (goat2-mobile-transport `svc/outbox.rs`) exports its whole state sealed with AES-256-GCM
 * under a 32-byte data key. This store keeps the sealed state in a file and the data key in the
 * Keychain, so neither alone reveals anything. A tombstone file (plain JSON, no secrets) records a
 * revocation or key loss.
 *
 * Wipes are crash-safe: the tombstone is written first, marked pending and with the next wipe
 * generation, then the sealed state and data key are deleted, then the mark is cleared. The sealed
 * file records the generation it was saved under, so a load finishes an interrupted wipe and never
 * restores state saved before the last wipe (also one a save raced past the wipe). An active
 * tombstone refuses every load and save until the phone is paired again (`reinstate`, the only call
 * that clears it); its time stays as the floor below which a stale approval never comes back.
 */

import { loadCrypto, loadFileSystem } from "../native/lazyNativeModules";

export type OfflineTombstoneReason =
  | "ws-4401"
  | "room-revoked"
  | "sealed-key-lost"
  | "environment-removed";

export interface OfflineTombstone {
  readonly reason: OfflineTombstoneReason;
  /** Approvals decided at or before this time are refused from now on. */
  readonly atMs: number;
  /** The environment is refused outright until it is paired again. */
  readonly active: boolean;
}

/** The tombstone file: the tombstone plus the wipe generation and whether that wipe finished. */
interface TombstoneRecord extends OfflineTombstone {
  readonly generation: number;
  readonly pending: boolean;
}

export type OfflineStoreLoad =
  | { readonly kind: "empty"; readonly floorMs: number }
  | {
      readonly kind: "sealed";
      readonly sealed: string;
      readonly dek: string;
      readonly floorMs: number;
    }
  /** The sealed state is there but its data key is gone: the caller wipes and fails closed. */
  | { readonly kind: "key-lost" }
  | { readonly kind: "tombstoned"; readonly tombstone: OfflineTombstone };

/** Plain files outside the client cache (clearing caches must not resurrect or drop approvals). */
export interface OfflineFiles {
  readonly read: (name: string) => Promise<string | null>;
  readonly write: (name: string, contents: string) => Promise<void>;
  readonly remove: (name: string) => Promise<void>;
}

/** The Keychain. */
export interface OfflineKeyStore {
  readonly getItem: (key: string) => Promise<string | null>;
  readonly setItem: (key: string, value: string) => Promise<void>;
  readonly removeItem: (key: string) => Promise<void>;
}

/**
 * The longest sealed state: the state JSON carries each of 256 uplink envelopes (at most 66,112 bytes: header with three
 * 128-byte ids, signer, salt, nonce, 64 KiB payload, tag, signature) as standard base64 plus up to 1 KiB of fields, and
 * 4 MiB for the replay and answer records; nonce and tag are added and the whole is unpadded base64url. Equal to
 * `MAX_SEALED_STATE_CHARS` in crates/goat2-client-ffi/src/pen_outbox_ffi.rs.
 */
const MAX_STATE_JSON_BYTES = 256 * (Math.ceil(66_112 / 3) * 4 + 1024) + 4 * 1024 * 1024;
export const MAX_SEALED_STATE_CHARS = Math.ceil(((MAX_STATE_JSON_BYTES + 12 + 16) * 4) / 3);

const DEK_BYTES = 32;
const DEK_PATTERN = /^[0-9a-f]{64}$/;

export class OfflineStoreRefusedError extends Error {
  readonly tombstone: OfflineTombstone;
  constructor(tombstone: OfflineTombstone) {
    super(`The offline outbox for this machine is refused (${tombstone.reason}).`);
    this.name = "OfflineStoreRefusedError";
    this.tombstone = tombstone;
  }
}

const fileStem = (environmentId: string) => `offline-outbox/${encodeURIComponent(environmentId)}`;
export const sealedFileName = (environmentId: string) => `${fileStem(environmentId)}.sealed`;
export const tombstoneFileName = (environmentId: string) =>
  `${fileStem(environmentId)}.tombstone.json`;
export const dekKeyName = (environmentId: string) =>
  `goat.offline-outbox.dek.${encodeURIComponent(environmentId)}`;

const REASONS: ReadonlyArray<OfflineTombstoneReason> = [
  "ws-4401",
  "room-revoked",
  "sealed-key-lost",
  "environment-removed",
];

/** A tombstone that does not read is the strictest one: refused, nothing older comes back. */
const UNREADABLE_TOMBSTONE: TombstoneRecord = {
  reason: "ws-4401",
  atMs: Number.MAX_SAFE_INTEGER,
  active: true,
  generation: Number.MAX_SAFE_INTEGER,
  pending: true,
};

function parseTombstone(raw: string | null): TombstoneRecord | null {
  if (raw === null) return null;
  try {
    const value: unknown = JSON.parse(raw);
    if (typeof value === "object" && value !== null) {
      const { reason, atMs, active, generation, pending } = value as Record<string, unknown>;
      if (
        typeof reason === "string" &&
        (REASONS as ReadonlyArray<string>).includes(reason) &&
        typeof atMs === "number" &&
        Number.isFinite(atMs) &&
        typeof active === "boolean" &&
        typeof generation === "number" &&
        Number.isSafeInteger(generation) &&
        typeof pending === "boolean"
      ) {
        return { reason: reason as OfflineTombstoneReason, atMs, active, generation, pending };
      }
    }
  } catch {}
  return UNREADABLE_TOMBSTONE;
}

/** The sealed file: the native sealed state and the wipe generation it was saved under. */
function parseSealed(raw: string | null): { generation: number; sealed: string } | null {
  if (raw === null || raw === "") return null;
  try {
    const value: unknown = JSON.parse(raw);
    if (typeof value === "object" && value !== null) {
      const { g, s } = value as Record<string, unknown>;
      if (typeof g === "number" && Number.isSafeInteger(g) && typeof s === "string" && s !== "") {
        return { generation: g, sealed: s };
      }
    }
  } catch {}
  // unreadable: treated as saved before every wipe
  return { generation: -1, sealed: "" };
}

const publicTombstone = ({ reason, atMs, active }: TombstoneRecord): OfflineTombstone => ({
  reason,
  atMs,
  active,
});

function toHex(bytes: Uint8Array): string {
  const parts: string[] = [];
  for (const b of bytes) parts.push(b.toString(16).padStart(2, "0"));
  return parts.join("");
}

export interface EncryptedOfflineStore {
  readonly load: (environmentId: string) => Promise<OfflineStoreLoad>;
  /** The environment's data key (hex), made on first use. Refused while tombstoned. */
  readonly ensureDek: (environmentId: string) => Promise<string>;
  /**
   * The environment's existing data key (hex), or null when it is gone: an open outbox never makes a new one, because a
   * vanished key means its sealed state can no longer be trusted (fail closed). Refused while tombstoned.
   */
  readonly existingDek: (environmentId: string) => Promise<string | null>;
  /** Saves the native outbox's sealed state (base64). Refused while tombstoned. */
  readonly save: (environmentId: string, sealed: string) => Promise<void>;
  /**
   * Writes the tombstone (pending, next generation), deletes the sealed state and the data key, then
   * marks the wipe done. An active tombstone stays active whatever the new reason.
   */
  readonly wipe: (
    environmentId: string,
    reason: OfflineTombstoneReason,
    atMs: number,
    options: { readonly active: boolean },
  ) => Promise<OfflineTombstone>;
  readonly tombstone: (environmentId: string) => Promise<OfflineTombstone | null>;
  /** Paired again: lifts the refusal and keeps the floor. */
  readonly reinstate: (environmentId: string) => Promise<void>;
}

export function makeEncryptedOfflineStore(deps: {
  readonly files: OfflineFiles;
  readonly keys: OfflineKeyStore;
  readonly randomBytes: (count: number) => Promise<Uint8Array>;
}): EncryptedOfflineStore {
  const { files, keys } = deps;
  // One operation per environment at a time: every tombstone read-modify-write sees the last one.
  const queues = new Map<string, Promise<unknown>>();
  const exclusive = <A>(environmentId: string, run: () => Promise<A>): Promise<A> => {
    const next = (queues.get(environmentId) ?? Promise.resolve()).then(run, run);
    const tail = next.then(
      () => undefined,
      () => undefined,
    );
    queues.set(environmentId, tail);
    void tail.then(() => {
      if (queues.get(environmentId) === tail) queues.delete(environmentId);
    });
    return next;
  };
  const readRecord = async (environmentId: string) =>
    parseTombstone(await files.read(tombstoneFileName(environmentId)));
  const deleteSecrets = (environmentId: string) =>
    Promise.all([
      files.remove(sealedFileName(environmentId)),
      keys.removeItem(dekKeyName(environmentId)),
    ]);
  /** Finishes a wipe a crash or failure interrupted; returns the settled record. */
  const settle = async (environmentId: string): Promise<TombstoneRecord | null> => {
    const record = await readRecord(environmentId);
    if (record === null || !record.pending) return record;
    await deleteSecrets(environmentId);
    if (record === UNREADABLE_TOMBSTONE) return record;
    const done = { ...record, pending: false };
    await files.write(tombstoneFileName(environmentId), JSON.stringify(done));
    return done;
  };
  const refuseIfActive = async (environmentId: string) => {
    const record = await settle(environmentId);
    if (record?.active) throw new OfflineStoreRefusedError(publicTombstone(record));
    return record;
  };
  const methods: EncryptedOfflineStore = {
    load: async (environmentId) => {
      const record = await settle(environmentId);
      if (record?.active) return { kind: "tombstoned", tombstone: publicTombstone(record) };
      const floorMs = record?.atMs ?? 0;
      const saved = parseSealed(await files.read(sealedFileName(environmentId)));
      if (saved === null) return { kind: "empty", floorMs };
      if (saved.generation < (record?.generation ?? 0) || saved.sealed === "") {
        // saved before the last wipe (or unreadable): it never comes back
        await deleteSecrets(environmentId);
        return { kind: "empty", floorMs };
      }
      const dek = await keys.getItem(dekKeyName(environmentId));
      if (dek === null || !DEK_PATTERN.test(dek)) return { kind: "key-lost" };
      return { kind: "sealed", sealed: saved.sealed, dek, floorMs };
    },
    ensureDek: async (environmentId) => {
      await refuseIfActive(environmentId);
      const existing = await keys.getItem(dekKeyName(environmentId));
      if (existing !== null && DEK_PATTERN.test(existing)) return existing;
      const bytes = await deps.randomBytes(DEK_BYTES);
      if (bytes.length !== DEK_BYTES)
        throw new Error("The random source returned a short data key.");
      const dek = toHex(bytes);
      bytes.fill(0);
      await keys.setItem(dekKeyName(environmentId), dek);
      return dek;
    },
    existingDek: async (environmentId) => {
      await refuseIfActive(environmentId);
      const existing = await keys.getItem(dekKeyName(environmentId));
      return existing !== null && DEK_PATTERN.test(existing) ? existing : null;
    },
    save: async (environmentId, sealed) => {
      const record = await refuseIfActive(environmentId);
      if (sealed.length === 0 || sealed.length > MAX_SEALED_STATE_CHARS) {
        throw new RangeError("The sealed offline outbox state is empty or over its cap.");
      }
      await files.write(
        sealedFileName(environmentId),
        JSON.stringify({ g: record?.generation ?? 0, s: sealed }),
      );
    },
    wipe: async (environmentId, reason, atMs, { active }) => {
      const previous = await readRecord(environmentId);
      const keepActive = previous?.active === true;
      const record: TombstoneRecord = {
        reason: keepActive && !active && previous !== null ? previous.reason : reason,
        atMs: Math.max(atMs, previous?.atMs ?? 0),
        active: active || keepActive,
        generation: Math.min((previous?.generation ?? 0) + 1, Number.MAX_SAFE_INTEGER),
        pending: true,
      };
      await files.write(tombstoneFileName(environmentId), JSON.stringify(record));
      await deleteSecrets(environmentId);
      await files.write(
        tombstoneFileName(environmentId),
        JSON.stringify({ ...record, pending: false }),
      );
      return publicTombstone(record);
    },
    tombstone: async (environmentId) => {
      const record = await readRecord(environmentId);
      return record === null ? null : publicTombstone(record);
    },
    reinstate: async (environmentId) => {
      const record = await settle(environmentId);
      if (record === null || !record.active || record === UNREADABLE_TOMBSTONE) return;
      await files.write(
        tombstoneFileName(environmentId),
        JSON.stringify({ ...record, active: false }),
      );
    },
  };
  return {
    load: (id) => exclusive(id, () => methods.load(id)),
    ensureDek: (id) => exclusive(id, () => methods.ensureDek(id)),
    existingDek: (id) => exclusive(id, () => methods.existingDek(id)),
    save: (id, sealed) => exclusive(id, () => methods.save(id, sealed)),
    wipe: (id, reason, atMs, options) =>
      exclusive(id, () => methods.wipe(id, reason, atMs, options)),
    tombstone: (id) => exclusive(id, () => methods.tombstone(id)),
    reinstate: (id) => exclusive(id, () => methods.reinstate(id)),
  };
}

/** The app's store: files under the document directory, the data key in the Keychain. */
export const encryptedOfflineStore: EncryptedOfflineStore = makeEncryptedOfflineStore({
  files: {
    read: async (name) => {
      const { File, Paths } = await loadFileSystem();
      const file = new File(Paths.document, name);
      return file.exists ? await file.text() : null;
    },
    write: async (name, contents) => {
      const [{ File, Paths }, { writeFileAtomically }] = await Promise.all([
        loadFileSystem(),
        import("../lib/atomic-file"),
      ]);
      await writeFileAtomically(new File(Paths.document, name), contents);
    },
    remove: async (name) => {
      const { File, Paths } = await loadFileSystem();
      const file = new File(Paths.document, name);
      if (file.exists) file.delete();
    },
  },
  keys: {
    getItem: async (key) => (await import("./namespaced-secure-store")).secureStore.getItem(key),
    setItem: async (key, value) =>
      (await import("./namespaced-secure-store")).secureStore.setItem(key, value),
    removeItem: async (key) =>
      (await import("./namespaced-secure-store")).secureStore.removeItem(key),
  },
  randomBytes: async (count) => (await loadCrypto()).getRandomBytes(count),
});
