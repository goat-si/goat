// One value per host client, readable outside React. A window can talk to another host after a reconnect, and nothing of one host's
// accounts or sessions may show for the other.
import { useSyncExternalStore } from "react";

export function clientStore<T>(empty: T) {
  interface Slot { value: T; readonly listeners: Set<() => void> }
  const slots = new WeakMap<object, Slot>();
  const slotOf = (client: object): Slot => {
    const known = slots.get(client);
    if (known) return known;
    const slot: Slot = { value: empty, listeners: new Set() };
    slots.set(client, slot);
    return slot;
  };
  const read = (client: object | null): T => (client ? slotOf(client).value : empty);
  const write = (client: object, value: T) => {
    const slot = slotOf(client);
    if (slot.value === value) return;
    slot.value = value;
    for (const listener of [...slot.listeners]) listener();
  };
  const subscribe = (client: object | null, listener: () => void) => {
    if (!client) return () => {};
    const { listeners } = slotOf(client);
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  const use = (client: object | null): T =>
    useSyncExternalStore((listener) => subscribe(client, listener), () => read(client), () => empty);
  return { read, write, subscribe, use };
}
