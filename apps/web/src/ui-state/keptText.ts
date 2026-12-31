// Text a person has typed and not sent or saved yet, kept while the app is open. Leaving the page, closing the panel or
// losing the connection unmounts a form; its text waits here under its place (keptPlace: which form, which thing, which
// machine) and is there again when the form comes back.
//
// - One store per owner (keptOwner), so nobody else reads it. A session whose owner is not confirmed
//   keeps its own, until its client goes: then the text goes to the window's next client if it is the same person's
//   (onSameOwner), else it is gone.
// - Memory only: nothing here is written to disk.
// - Never put the value of a secret in here. Secret values live in their open form alone.
// - Clear it after a successful save or send and when the person discards it. A failure keeps it.
import { useState, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { hostUiScopes } from "../host/hostIdentity.ts";
import { onSameOwner, presentOwner } from "../host/ownerHandover.ts";
import { baseClient } from "../host/scopedClients.ts";
import { joinKept, leftOfKept, type KeptFormName } from "./joinKept.ts";

export interface KeptStore<T> {
  readonly get: (place: string) => T | undefined;
  /** `undefined` from the change forgets the place. */
  readonly update: (place: string, change: (current: T | undefined) => T | undefined) => void;
  readonly subscribe: (listener: () => void) => () => void;
  /** Forward late save completions to the new store so they clear only what was sent. */
  readonly moveTo: (heir: KeptStore<T>, join: (place: string, earlier: T, moved: T) => T, left: (place: string, earlier: T, moved: T) => T | undefined) => void;
}

export function createKeptStore<T>(): KeptStore<T> {
  let movedTo: KeptStore<T> | null = null;
  const joins = new Map<string, { readonly left: T | undefined; readonly moved: T; readonly joined: T }>();
  const entries = new Map<string, T>();
  const listeners = new Set<() => void>();
  return {
    get: (place) => (movedTo ? movedTo.get(place) : entries.get(place)),
    update: (place, change) => {
      if (movedTo) {
        const join = joins.get(place);
        // What was sent from here went, so only what the earlier text had more is left of the two.
        return movedTo.update(place, (current) => (join && current === join.joined && change(join.moved) === undefined ? join.left : change(current)));
      }
      const current = entries.get(place);
      const next = change(current);
      if (next === current) return;
      if (next === undefined) entries.delete(place);
      else entries.set(place, next);
      for (const listener of [...listeners]) listener();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    moveTo: (heir, join, left) => {
      if (movedTo) return;
      for (const [place, moved] of entries) heir.update(place, (earlier) => {
        if (earlier === undefined) return moved;
        const joined = join(place, earlier, moved);
        joins.set(place, { left: left(place, earlier, moved), moved, joined });
        return joined;
      });
      entries.clear();
      movedTo = heir;
      for (const listener of [...listeners]) listener();
    },
  };
}

const sessionStores = new WeakMap<HostClient, KeptStore<unknown>>();
/** The confirmed owner's store. It outlives the client, which a host restart replaces, and ends with the next owner. */
let ownerStore: { readonly scope: string; readonly store: KeptStore<unknown> } | null = null;
/** The store each client used: a request of an earlier owner that ends late changes that one, and leaves the next owner's. */
const usedStores = new WeakMap<HostClient, { readonly scope: string; readonly store: KeptStore<unknown> }>();

/** Desktop owner IDs survive host restarts, and explicit host pages use the verified UI scope.
 * Without either identity, drafts stay with the client. */
export function keptOwner(client: HostClient): string | null {
  const base = baseClient(client);
  return presentOwner(base) ?? hostUiScopes.get(base) ?? null;
}

export function keptStoreOf(client: HostClient): KeptStore<unknown> {
  const base = baseClient(client);
  const scope = keptOwner(client);
  if (scope !== null) {
    const used = usedStores.get(base);
    if (used?.scope === scope) return used.store;
    if (ownerStore?.scope !== scope) ownerStore = { scope, store: createKeptStore() };
    usedStores.set(base, ownerStore);
    return ownerStore.store;
  }
  let store = sessionStores.get(base);
  if (!store) sessionStores.set(base, (store = createKeptStore()));
  return store;
}

// What was typed before the account was confirmed goes to its owner. A confirmed owner's text is in ownerStore already.
onSameOwner((from, to) => {
  if (keptOwner(from) === null) sessionStores.get(from)?.moveTo(keptStoreOf(to), joinKept, leftOfKept);
});

/** Names one form of one thing. Pass the machine too when the thing can live on another one. */
export function keptPlace(form: KeptFormName, ...thing: ReadonlyArray<string | number | null | undefined>): string {
  return JSON.stringify([form, ...thing.map((part) => part ?? null)]);
}

export type KeepText<T> = (next: T | undefined | ((current: T | undefined) => T | undefined)) => void;

/** Keep the setter usable after unmount so a pending save can still clear the text it sent. */
export function useKeptText<T>(place: string | null): readonly [T | undefined, KeepText<T>] {
  const client = useOptionalHostClient();
  const [own] = useState(() => createKeptStore<unknown>());
  // A null place confines an edit to this mounted form, even when a client owns other drafts.
  const store = client && place !== null ? keptStoreOf(client) : own;
  const key = place ?? "";
  const read = () => store.get(key) as T | undefined;
  const kept = useSyncExternalStore(store.subscribe, read, read);
  const keep: KeepText<T> = (next) => {
    store.update(key, (current) =>
      typeof next === "function" ? (next as (current: T | undefined) => T | undefined)(current as T | undefined) : next);
  };
  return [kept, keep];
}

/** For the end of a save or send: forgets the text only while it is still what was sent. */
export function unlessChanged<T>(sent: T | undefined): (current: T | undefined) => T | undefined {
  // The same text may have been written once more, or put together again from its fields.
  return (current) => (current === sent || JSON.stringify(current) === JSON.stringify(sent) ? undefined : current);
}

/** What is kept for `place` now, for a page that only has to know it once: nothing is subscribed. */
export function readKept<T>(client: HostClient | null, place: string): T | undefined {
  return client ? (keptStoreOf(client).get(place) as T | undefined) : undefined;
}

export interface KeptForm<T> {
  readonly values: T;
  /** Whether anything was written into the form since it was last cleared. */
  readonly begun: boolean;
  readonly set: <K extends keyof T>(field: K) => (next: T[K] | ((current: T[K]) => T[K])) => void;
  readonly clear: () => void;
  /** Call the one of the render that sent the form, when it was taken: what was written since then stays. */
  readonly sent: () => void;
}

export function useKeptForm<T extends object>(place: string | null, start: T): KeptForm<T> {
  const [kept, keep] = useKeptText<T>(place);
  return {
    values: kept ?? start,
    begun: kept !== undefined,
    set: (field) => (next) => keep((current) => {
      const values = current ?? start;
      const value = typeof next === "function" ? (next as (current: T[typeof field]) => T[typeof field])(values[field]) : next;
      return { ...values, [field]: value };
    }),
    clear: () => keep(undefined),
    sent: () => keep(unlessChanged(kept)),
  };
}

export interface KeptEdit {
  /** What the field shows: the text in work, else what is saved. */
  readonly text: string;
  readonly edited: boolean;
  /** Somebody saved another text since this one was begun. */
  readonly newer: boolean;
  readonly write: (text: string) => void;
  /** Goes back to what is saved. */
  readonly drop: () => void;
  /** Call it when `text` was saved: it is no longer kept, and what was typed after it goes on from there. */
  readonly saved: (text: string) => void;
}

/** The unsaved edit of one saved text. `saved` is null while the host has not said what is saved. */
export function useKeptEdit(place: string, saved: string | null): KeptEdit {
  const [kept, keep] = useKeptText<{ readonly text: string; readonly base: string }>(place);
  const edit = kept !== undefined && kept.text !== saved ? kept : undefined;
  return {
    text: edit?.text ?? saved ?? "",
    edited: edit !== undefined,
    newer: edit !== undefined && saved !== null && edit.base !== saved,
    write: (text) => keep((current) => {
      const base = current !== undefined && current.text !== saved ? current.base : saved ?? "";
      // Back at its start is no edit any more, unless somebody saved another text: then the person chooses.
      return text === (saved ?? base) ? undefined : { text, base };
    }),
    drop: () => keep(undefined),
    saved: (text) => keep((current) => (current === undefined || current.text === text ? undefined : { ...current, base: text })),
  };
}
