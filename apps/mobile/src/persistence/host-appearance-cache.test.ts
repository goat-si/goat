import { describe, expect, it, vi } from "vite-plus/test";
import type { MobileHostAppearance } from "../lib/hostAppearance";
import {
  createMemoryKvBackend,
  resetHotShellStoreForTests,
  type HotShellKvStore,
} from "./hot-shell-store";
import {
  HOST_APPEARANCE_CACHE_KEY,
  readCachedHostAppearanceSync,
  readCachedSyncHostThemeSync,
  stripTransientHostAppearance,
  writeCachedHostAppearanceAsync,
  writeCachedSyncHostThemeAsync,
  writeLastActiveHostAppearanceEnvironmentAsync,
} from "./host-appearance-cache";

const SAMPLE_THEME: MobileHostAppearance = {
  themeId: "warm-paper",
  environmentTheme: {
    id: "warm-paper",
    label: "Warm Paper",
    appearance: "light",
    colors: { canvas: "#f7f1e3", text: "#2b2620" },
    variants: { dark: { canvas: "#1c1917" } },
  },
  layout: { composerStyle: "docked", toolbarVisibility: { attach: false } },
  themeReview: {
    generation: 3,
    snapshotId: "s3",
    expiresAt: "2026-12-12T00:00:15.000Z",
    applied: { themeId: "warm-paper" },
  },
};

describe("host-appearance-cache", () => {
  it("strips transient themeReview and drops cleared or mismatched themes with no layout", () => {
    const stripped = stripTransientHostAppearance(SAMPLE_THEME);
    expect(stripped).toEqual({
      themeId: "warm-paper",
      environmentTheme: SAMPLE_THEME.environmentTheme,
      layout: SAMPLE_THEME.layout,
    });
    expect(stripped?.themeReview).toBeUndefined();

    // Default / cleared payload with no layout returns null.
    expect(stripTransientHostAppearance({ themeId: "default" })).toBeNull();
    expect(
      stripTransientHostAppearance({
        themeId: "other",
        environmentTheme: SAMPLE_THEME.environmentTheme,
      }),
    ).toBeNull();

    // Layout-only override is preserved even without an environmentTheme.
    expect(stripTransientHostAppearance({ layout: { cornerRadius: "sharp" } })).toEqual({
      layout: { cornerRadius: "sharp" },
    });
  });

  it("deduplicates identical writes, recovers from corrupt JSON, and caps cached environments", async () => {
    const base = createMemoryKvBackend();
    const flushSpy = vi.fn(async (entries: ReadonlyArray<readonly [string, string | null]>) => {
      for (const [key, value] of entries) {
        if (value === null) base.deleteKeySync(key);
        else base.setStringSync(key, value);
      }
    });
    const kv: HotShellKvStore = { ...base, flushBatchAsync: flushSpy };

    // Corrupt JSON fails open to defaults.
    base.setStringSync(HOST_APPEARANCE_CACHE_KEY, "{not valid json");
    expect(readCachedHostAppearanceSync(null, kv)).toBeNull();
    expect(readCachedSyncHostThemeSync(kv)).toBe(true);

    // Writing same payload via default store deduplicates KV writes.
    await writeCachedHostAppearanceAsync("env-1", SAMPLE_THEME, kv);
    expect(readCachedHostAppearanceSync("env-1", kv)?.environmentTheme?.id).toBe("warm-paper");
    expect(readCachedHostAppearanceSync(null, kv)?.environmentTheme?.id).toBe("warm-paper");

    // Switching last active machine updates cold-start target.
    await writeLastActiveHostAppearanceEnvironmentAsync("env-2", kv);
    // A late action or stream answer from the previous machine must not steal focus.
    await writeCachedHostAppearanceAsync("env-1", SAMPLE_THEME, kv);
    expect(readCachedHostAppearanceSync(null, kv)).toBeNull();
    expect(readCachedHostAppearanceSync("env-1", kv)?.environmentTheme?.id).toBe("warm-paper");

    // Sync opt-out mirror persists cleanly.
    await writeCachedSyncHostThemeAsync(false, kv);
    expect(readCachedSyncHostThemeSync(kv)).toBe(false);

    // Writing identical payload through the default store skips redundant KV writes.
    const defaultBase = createMemoryKvBackend();
    const defaultFlushSpy = vi.fn(
      async (entries: ReadonlyArray<readonly [string, string | null]>) => {
        for (const [key, value] of entries) {
          if (value === null) defaultBase.deleteKeySync(key);
          else defaultBase.setStringSync(key, value);
        }
      },
    );
    resetHotShellStoreForTests({ ...defaultBase, flushBatchAsync: defaultFlushSpy });
    await writeCachedHostAppearanceAsync("env-dedupe", SAMPLE_THEME);
    await writeCachedHostAppearanceAsync("env-dedupe", SAMPLE_THEME);
    expect(defaultFlushSpy).toHaveBeenCalledTimes(1);
    resetHotShellStoreForTests();

    // LRU cap bounds persisted entries to 20 machines.
    for (let i = 0; i < 25; i += 1) {
      await writeCachedHostAppearanceAsync(`env-cap-${i}`, SAMPLE_THEME, kv);
    }
    expect(readCachedHostAppearanceSync("env-cap-0", kv)).toBeNull();
    expect(readCachedHostAppearanceSync("env-cap-24", kv)?.environmentTheme?.id).toBe("warm-paper");
  });
});
