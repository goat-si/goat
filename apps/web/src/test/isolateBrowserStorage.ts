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
