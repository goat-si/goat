// Legacy older-host fallback: threads whose automatic PR discovery this device holds back after
// an unlink when connected to an older host that does not advertise `host_status.threadPrTracking`
// (and therefore lacks host-side unlink tombstones). Modern hosts with `threadPrTracking: true`
// never write or consult this hold so discovery still finds new branch PRs while skipping tombstones.
const STORAGE_KEY = "goat2.threadPr.discoveryHeld.v1";
const MAX_HELD_THREADS = 500;

// Every read goes to storage so all tabs agree. After a read or write fails (no storage, quota), this tab keeps its
// own copy in memory until a write succeeds again.
let memory: string[] = [];
let storageCurrent = true;

function load(): string[] {
  if (!storageCurrent) return memory;
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return memory;
  }
}

function save(next: string[]): void {
  memory = next;
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    storageCurrent = true;
  } catch {
    storageCurrent = false;
  }
}

export function holdThreadPrDiscovery(threadId: string): void {
  const held = load().filter((id) => id !== threadId);
  held.push(threadId);
  save(held.slice(-MAX_HELD_THREADS));
}

export function releaseThreadPrDiscovery(threadId: string): void {
  const held = load();
  if (held.includes(threadId)) save(held.filter((id) => id !== threadId));
}

export function isThreadPrDiscoveryHeld(threadId: string): boolean {
  return load().includes(threadId);
}

export function resetThreadPrDiscoveryHoldForTests(): void {
  memory = [];
  storageCurrent = true;
  try {
    window.localStorage.removeItem(STORAGE_KEY);
  } catch {
    // ignore
  }
}
