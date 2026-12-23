/**
 * Memory-only store for keys the person pasted but has not decided about yet.
 *
 * Values live in one private map. Snapshots, listeners and JSON output carry names and masked previews
 * only, so a value cannot reach a draft, a synced record or the editor's undo history through this store.
 */
import { isKeyShaped } from "./secretPaste.ts";

export type PendingKeyStatus = "pending" | "saving" | "saved" | "error";

export interface PendingKey<Meta = unknown> {
  readonly id: string;
  readonly scopeKey: string;
  readonly name: string;
  readonly maskedPreview: string;
  /** `[secret:NAME]`, the only form that enters the message. */
  readonly placeholder: string;
  readonly status: PendingKeyStatus;
  /** Set when this name was already taken, so the person can replace the older key. */
  readonly duplicateOfId?: string;
  readonly savedRef?: string;
  readonly errorMessage?: string;
  readonly meta: Meta;
}

export interface NewPendingKey<Meta> {
  readonly name: string;
  readonly value: string;
  readonly maskedPreview: string;
  readonly meta: Meta;
  /** The name before a caller made it unique, so a clash with an older key can still be offered as a replacement. */
  readonly wantedName?: string;
}

export interface PlaceholderChange {
  readonly from: string;
  readonly to: string;
}

export type RenameResult =
  | ({ readonly ok: true } & PlaceholderChange)
  | { readonly ok: false; readonly reason: "invalid_name" | "name_taken" | "not_found" | "busy" };

export interface PendingKeyStore<Meta> {
  readonly add: (
    scopeKey: string,
    keys: ReadonlyArray<NewPendingKey<Meta>>,
  ) => ReadonlyArray<PendingKey<Meta>>;
  readonly list: (scopeKey: string) => ReadonlyArray<PendingKey<Meta>>;
  readonly subscribe: (listener: () => void) => () => void;
  /** The value, for a protected reveal or the one place it is used. Never keep it in component state. */
  readonly read: (id: string) => string | undefined;
  readonly rename: (scopeKey: string, id: string, name: string) => RenameResult;
  readonly replaceDuplicate: (scopeKey: string, id: string) => PlaceholderChange | null;
  /** Removes the key and returns its value once, for a confirmed "paste as is". */
  readonly take: (
    scopeKey: string,
    id: string,
  ) => { readonly value: string; readonly placeholder: string } | null;
  readonly remove: (scopeKey: string, id: string) => PendingKey<Meta> | null;
  readonly beginSave: (scopeKey: string, id: string) => string | null;
  readonly finishSave: (
    scopeKey: string,
    id: string,
    result: { readonly savedRef: string } | { readonly errorMessage: string },
  ) => PendingKey<Meta> | null;
  /** Moves a new thread's keys to the thread its first message created. */
  readonly moveScope: (from: string, to: string) => void;
  /** Drops chips whose value is already in the vault. */
  readonly dropSaved: (scopeKey: string) => void;
  /** Forgets every key in the scope with this value, once a card has delivered it. */
  readonly forgetValue: (scopeKey: string, value: string) => void;
  readonly clearScope: (scopeKey: string) => void;
}

const MAX_NAME_LENGTH = 128;

/** Names go into a `[secret:NAME]` placeholder that the agent reads, so a key pasted as the name is refused. */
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

export function pendingKeyPlaceholder(name: string): string {
  return "[secret:" + name + "]";
}

/** A saved key gave its placeholder up for a vault reference, so its name is free again. */
function isNameTaken(keys: ReadonlyArray<PendingKey<unknown>>, name: string): boolean {
  return keys.some((key) => key.status !== "saved" && key.name === name);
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

export function createPendingKeyStore<Meta>(options?: {
  readonly nextId?: () => string;
}): PendingKeyStore<Meta> {
  const values = new Map<string, string>();
  const scopes = new Map<string, ReadonlyArray<PendingKey<Meta>>>();
  const listeners = new Set<() => void>();
  const empty: ReadonlyArray<PendingKey<Meta>> = Object.freeze([]);
  let sequence = 0;
  const nextId = options?.nextId ?? (() => "key_" + (sequence += 1));

  const list = (scopeKey: string) => scopes.get(scopeKey) ?? empty;
  const write = (scopeKey: string, keys: ReadonlyArray<PendingKey<Meta>>) => {
    if (keys.length === 0) scopes.delete(scopeKey);
    else scopes.set(scopeKey, Object.freeze([...keys]));
    for (const listener of listeners) listener();
  };
  const find = (scopeKey: string, id: string) => list(scopeKey).find((key) => key.id === id);
  const patch = (scopeKey: string, id: string, next: PendingKey<Meta>) =>
    write(
      scopeKey,
      list(scopeKey).map((key) => (key.id === id ? next : key)),
    );
  const drop = (scopeKey: string, id: string) => {
    values.delete(id);
    write(
      scopeKey,
      list(scopeKey)
        .filter((key) => key.id !== id)
        .map((key) => {
          if (key.duplicateOfId !== id) return key;
          const { duplicateOfId: _gone, ...rest } = key;
          return rest;
        }),
    );
  };

  return {
    list,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    read: (id) => values.get(id),
    add: (scopeKey, keys) => {
      const added: PendingKey<Meta>[] = [];
      const current = [...list(scopeKey)];
      const byValue = new Map<string, PendingKey<Meta>>();
      const byName = new Map<string, PendingKey<Meta>>();
      const remember = (item: PendingKey<Meta>) => {
        const value = values.get(item.id);
        if (value !== undefined) byValue.set(value, item);
        if (item.status !== "saved" && !byName.has(item.name)) byName.set(item.name, item);
      };
      current.forEach(remember);
      const allocateName = createNameAllocator(byName.keys());
      for (const key of keys) {
        const same = byValue.get(key.value);
        if (same) {
          added.push(same);
          continue;
        }
        const base = isValidPendingKeyName(key.name) ? key.name : "SECRET";
        const wanted = key.wantedName ?? base;
        const taken = byName.get(wanted);
        const name = allocateName(base);
        const id = nextId();
        values.set(id, key.value);
        const created: PendingKey<Meta> = {
          id,
          scopeKey,
          name,
          maskedPreview: key.maskedPreview,
          placeholder: pendingKeyPlaceholder(name),
          status: "pending",
          meta: key.meta,
          ...(taken ? { duplicateOfId: taken.id } : {}),
        };
        current.push(created);
        remember(created);
        added.push(created);
      }
      write(scopeKey, current);
      return added;
    },
    rename: (scopeKey, id, rawName) => {
      const name = rawName.trim();
      const key = find(scopeKey, id);
      if (!key) return { ok: false, reason: "not_found" };
      if (key.status === "saving" || key.status === "saved") return { ok: false, reason: "busy" };
      if (!isValidPendingKeyName(name)) return { ok: false, reason: "invalid_name" };
      if (isNameTaken(list(scopeKey).filter((item) => item.id !== id), name)) {
        return { ok: false, reason: "name_taken" };
      }
      const { duplicateOfId: _resolved, errorMessage: _error, ...rest } = key;
      const placeholder = pendingKeyPlaceholder(name);
      patch(scopeKey, id, { ...rest, name, placeholder, status: "pending" });
      return { ok: true, from: key.placeholder, to: placeholder };
    },
    replaceDuplicate: (scopeKey, id) => {
      const key = find(scopeKey, id);
      const older = key?.duplicateOfId ? find(scopeKey, key.duplicateOfId) : undefined;
      const value = values.get(id);
      if (!key || !older || value === undefined) return null;
      if (key.status === "saving" || older.status === "saving" || older.status === "saved") return null;
      values.set(older.id, value);
      patch(scopeKey, older.id, { ...older, maskedPreview: key.maskedPreview, meta: key.meta });
      drop(scopeKey, id);
      return { from: key.placeholder, to: older.placeholder };
    },
    take: (scopeKey, id) => {
      const key = find(scopeKey, id);
      const value = values.get(id);
      if (!key || value === undefined || key.status === "saving") return null;
      drop(scopeKey, id);
      return { value, placeholder: key.placeholder };
    },
    remove: (scopeKey, id) => {
      const key = find(scopeKey, id);
      if (!key) return null;
      drop(scopeKey, id);
      return key;
    },
    beginSave: (scopeKey, id) => {
      const key = find(scopeKey, id);
      const value = values.get(id);
      if (!key || value === undefined || key.status === "saving" || key.status === "saved") return null;
      const { errorMessage: _error, ...rest } = key;
      patch(scopeKey, id, { ...rest, status: "saving" });
      return value;
    },
    finishSave: (startedIn, id, result) => {
      const saved = "savedRef" in result;
      if (saved) values.delete(id);
      // The key may have moved to a new thread while the vault was saving it.
      let scopeKey = startedIn;
      for (const [scope, held] of scopes) if (held.some((item) => item.id === id)) scopeKey = scope;
      const key = find(scopeKey, id);
      if (!key) return null;
      const next: PendingKey<Meta> = "savedRef" in result
        ? { ...key, status: "saved", savedRef: result.savedRef }
        : { ...key, status: "error", errorMessage: result.errorMessage };
      patch(scopeKey, id, next);
      return next;
    },
    moveScope: (from, to) => {
      const moving = list(from);
      if (from === to || moving.length === 0) return;
      scopes.delete(from);
      write(to, [...list(to), ...moving.map((key) => ({ ...key, scopeKey: to }))]);
    },
    dropSaved: (scopeKey) => {
      const keys = list(scopeKey);
      const kept = keys.filter((key) => key.status !== "saved");
      if (kept.length !== keys.length) write(scopeKey, kept);
    },
    forgetValue: (scopeKey, value) => {
      for (const key of list(scopeKey)) if (values.get(key.id) === value) drop(scopeKey, key.id);
    },
    clearScope: (scopeKey) => {
      const keys = list(scopeKey);
      if (keys.length === 0) return;
      for (const key of keys) values.delete(key.id);
      write(scopeKey, []);
    },
  };
}
