// P14-6: the IndexedDB side of the composer draft store (composerDraftPersistence.ts). A draft whose JSON is larger
// than COMPOSER_DRAFT_SPILL_MIN_BYTES lives here as one string per written version, and localStorage keeps only a
// small reference to it. Loaded with import() the first time a draft spills or the stored index names a spilled draft,
// so the entry bundle never carries it. Every failure (no IndexedDB, a blocked or failed open, a quota error) answers
// null or false: the caller then keeps the draft inline in localStorage, as before P14-6.

const DB_VERSION = 1;
const STORE = "drafts";

export interface DraftBlobStore {
  /** Writes every pair in one transaction; false when it did not commit (quota, a closed database). */
  put(pairs: ReadonlyArray<readonly [key: string, json: string]>): Promise<boolean>;
  /** The stored JSON of each key that has one; null when the read did not complete (a key may still exist). */
  get(keys: ReadonlyArray<string>): Promise<Map<string, string> | null>;
  keys(): Promise<string[]>;
  delete(keys: ReadonlyArray<string>): Promise<boolean>;
}

function settle<T>(request: IDBRequest<T>): Promise<T | null> {
  return new Promise((resolve) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => resolve(null);
  });
}

function committed(transaction: IDBTransaction): Promise<boolean> {
  return new Promise((resolve) => {
    transaction.oncomplete = () => resolve(true);
    transaction.onerror = () => resolve(false);
    transaction.onabort = () => resolve(false);
  });
}

function openDatabase(factory: IDBFactory, name: string): Promise<IDBDatabase | null> {
  return new Promise((resolve) => {
    let request: IDBOpenDBRequest;
    try {
      request = factory.open(name, DB_VERSION);
    } catch {
      resolve(null);
      return;
    }
    request.onupgradeneeded = () => {
      if (!request.result.objectStoreNames.contains(STORE)) request.result.createObjectStore(STORE);
    };
    request.onsuccess = () => {
      const db = request.result;
      // Another tab upgrading the schema closes this connection; the next spill opens a new one.
      db.onversionchange = () => db.close();
      resolve(db);
    };
    request.onerror = () => resolve(null);
    request.onblocked = () => resolve(null);
  });
}

/** The blob store in database `name` (one per draft index). */
export async function openDraftBlobStore(name: string): Promise<DraftBlobStore | null> {
  const factory = typeof indexedDB === "undefined" ? undefined : indexedDB;
  if (factory === undefined) return null;
  const db = await openDatabase(factory, name);
  if (db === null) return null;
  const transaction = (mode: IDBTransactionMode, durability: IDBTransactionDurability = "default"): IDBTransaction | null => {
    try {
      return db.transaction(STORE, mode, { durability });
    } catch {
      return null;
    }
  };
  return {
    async put(pairs) {
      // Strict: once this resolves, localStorage may name the blob, so it must survive an OS crash as well. Writes
      // are rare and run in idle time.
      const tx = transaction("readwrite", "strict");
      if (tx === null) return false;
      const done = committed(tx);
      try {
        const store = tx.objectStore(STORE);
        for (const [key, json] of pairs) store.put(json, key);
      } catch {
        tx.abort();
      }
      return done;
    },
    async get(keys) {
      const tx = transaction("readonly");
      if (tx === null) return null;
      const done = committed(tx);
      let values: unknown[];
      try {
        const store = tx.objectStore(STORE);
        values = await Promise.all(keys.map((key) => settle<unknown>(store.get(key))));
      } catch {
        return null;
      }
      // Only a read that completed says a key is missing; an aborted or failed one says nothing.
      if (!(await done)) return null;
      const found = new Map<string, string>();
      keys.forEach((key, index) => {
        const value = values[index];
        if (typeof value === "string") found.set(key, value);
      });
      return found;
    },
    async keys() {
      const tx = transaction("readonly");
      if (tx === null) return [];
      const keys = await settle(tx.objectStore(STORE).getAllKeys());
      return (keys ?? []).filter((key): key is string => typeof key === "string");
    },
    async delete(keys) {
      if (keys.length === 0) return true;
      const tx = transaction("readwrite");
      if (tx === null) return false;
      const done = committed(tx);
      const store = tx.objectStore(STORE);
      for (const key of keys) store.delete(key);
      return done;
    },
  };
}
