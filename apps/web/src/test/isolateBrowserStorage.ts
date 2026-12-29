// Each browser test file runs in its own iframe, but every iframe shares the test page's origin and so one
// localStorage, and the app's stores persist to it and rehydrate from it when their module loads. Files running in
// parallel then see each other's state: CI 47279352025 (attempt 2) failed MinimapHoverOnly because another file had
// left "goat:right-panel-state:v2" with t-billing's right panel open, which narrowed the timeline below the persistent
// gutter; SpacesChip once counted tabs another file left. Each file gets its own empty localStorage here, as a fresh
// browser profile would give it. Setup files run before the test file's imports, so every store reads this one.
class MemoryStorage implements Storage {
  readonly #items = new Map<string, string>();

  get length(): number {
    return this.#items.size;
  }

  clear(): void {
    this.#items.clear();
  }

  getItem(key: string): string | null {
    return this.#items.get(String(key)) ?? null;
  }

  key(index: number): string | null {
    return [...this.#items.keys()][index] ?? null;
  }

  removeItem(key: string): void {
    this.#items.delete(String(key));
  }

  setItem(key: string, value: string): void {
    this.#items.set(String(key), String(value));
  }
}

Object.defineProperty(window, "localStorage", { configurable: true, value: new MemoryStorage() });

// The files of one parallel session also run one after another in the same browser context, so what one writes to the
// origin's private file storage is still there for the next: CI 52400616179 failed officePack because an earlier file had
// downloaded the document viewer. A worker that was ended while it wrote keeps its file locked until the browser has
// stopped it, hence the second tries.
const PRIVATE_STORAGE_MS = 15_000;

async function emptyPrivateStorage(): Promise<void> {
  const root = await navigator.storage.getDirectory();
  const names: string[] = [];
  for await (const name of (root as unknown as { keys(): AsyncIterable<string> }).keys()) names.push(name);
  const end = performance.now() + PRIVATE_STORAGE_MS;
  for (const name of names) {
    while (true) {
      try {
        await root.removeEntry(name, { recursive: true });
        break;
      } catch (cause) {
        const locked = cause instanceof DOMException && cause.name === "NoModificationAllowedError";
        if (!locked || performance.now() > end) throw cause;
        // discipline-allow: test-fixed-sleep pause between bounded tries: the browser tells nobody when it frees the file
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
  }
}

await emptyPrivateStorage();

export {};
