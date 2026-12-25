// A small preference in localStorage that every window shares. Reads are cached. A write starts from what storage holds
// now, so it never undoes what another window wrote since, and the `storage` event brings that window's writes here. With
// storage blocked or full the value lasts for this window only.
export interface StoredValue<T> {
  readonly get: () => T;
  readonly update: (change: (current: T) => T) => void;
  readonly subscribe: (onChange: () => void) => () => void;
}

/** `parse` gets the parsed JSON (null when absent or broken) and answers a valid value for anything. */
export function createStoredValue<T>(key: string, parse: (raw: unknown) => T): StoredValue<T> {
  const listeners = new Set<() => void>();
  let blocked = false;
  const read = (): T => {
    try {
      const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(key);
      return parse(raw === null ? null : JSON.parse(raw));
    } catch {
      return parse(null);
    }
  };
  let current = read();
  const notify = () => { for (const listener of [...listeners]) listener(); };
  if (typeof window !== "undefined") {
    window.addEventListener("storage", (event) => {
      if (event.key !== null && event.key !== key) return;
      blocked = false;
      current = read();
      notify();
    });
  }
  return {
    get: () => current,
    update: (change) => {
      current = change(blocked ? current : read());
      try {
        localStorage.setItem(key, JSON.stringify(current));
        blocked = false;
      } catch {
        blocked = true;
      }
      notify();
    },
    subscribe: (onChange) => {
      listeners.add(onChange);
      return () => listeners.delete(onChange);
    },
  };
}
