// A row arrangement kept on this device, for a host that does not store the person's layout (host_status.themeStudio).
export const ROW_SLOTS_STORAGE_KEY = "goat2:sidebar:row-slots";

const listeners = new Set<() => void>();
let cached: { readonly raw: string | null; readonly value: unknown } | null = null;

export function getDeviceRowSlots(): unknown {
  let raw: string | null = null;
  try {
    raw = window.localStorage.getItem(ROW_SLOTS_STORAGE_KEY);
  } catch {
    // Without storage there is no arrangement of this device's own.
  }
  if (cached?.raw !== raw || cached === null) {
    let value: unknown = null;
    try {
      value = raw === null ? null : JSON.parse(raw);
    } catch {
      value = null;
    }
    cached = { raw, value };
  }
  return cached.value;
}

export function setDeviceRowSlots(slots: unknown): boolean {
  try {
    if (slots === null) window.localStorage.removeItem(ROW_SLOTS_STORAGE_KEY);
    else window.localStorage.setItem(ROW_SLOTS_STORAGE_KEY, JSON.stringify(slots));
  } catch {
    return false;
  }
  for (const listener of listeners) listener();
  return true;
}

export function subscribeDeviceRowSlots(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
