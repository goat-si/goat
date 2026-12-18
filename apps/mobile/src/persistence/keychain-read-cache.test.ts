import { describe, expect, it, vi } from "vite-plus/test";

import { createKeychainReadCache } from "./keychain-read-cache";

describe("keychain read cache", () => {
  it("coalesces concurrent reads and caches resolved hits and misses", async () => {
    const backing = new Map<string, string>([["k1", "v1"]]);
    const getItem = vi.fn(async (key: string) => {
      await Promise.resolve();
      return backing.get(key) ?? null;
    });
    const cached = createKeychainReadCache({
      getItem,
      setItem: async (key, value) => {
        backing.set(key, value);
      },
      removeItem: async (key) => {
        backing.delete(key);
      },
    });

    const [a, b] = await Promise.all([cached.getItem("k1"), cached.getItem("k1")]);
    expect([a, b]).toEqual(["v1", "v1"]);
    expect(getItem).toHaveBeenCalledTimes(1);

    expect(await cached.getItem("k1")).toBe("v1");
    expect(getItem).toHaveBeenCalledTimes(1);

    expect(await cached.getItem("missing")).toBeNull();
    expect(await cached.getItem("missing")).toBeNull();
    expect(getItem).toHaveBeenCalledTimes(2);
  });

  it("invalidates on write, remove, explicit invalidation, and clear (sign-out)", async () => {
    const backing = new Map<string, string>([["token", "first"]]);
    const getItem = vi.fn(async (key: string) => backing.get(key) ?? null);
    const cached = createKeychainReadCache({
      getItem,
      setItem: async (key, value) => {
        backing.set(key, value);
      },
      removeItem: async (key) => {
        backing.delete(key);
      },
    });

    expect(await cached.getItem("token")).toBe("first");
    expect(getItem).toHaveBeenCalledTimes(1);

    await cached.setItem("token", "second");
    expect(await cached.getItem("token")).toBe("second");
    expect(getItem).toHaveBeenCalledTimes(1);

    await cached.removeItem("token");
    expect(await cached.getItem("token")).toBeNull();
    expect(getItem).toHaveBeenCalledTimes(1);

    backing.set("token", "third");
    cached.invalidate("token");
    expect(await cached.getItem("token")).toBe("third");
    expect(getItem).toHaveBeenCalledTimes(2);

    backing.set("token", "after-signout");
    cached.clear();
    expect(await cached.getItem("token")).toBe("after-signout");
    expect(getItem).toHaveBeenCalledTimes(3);
  });

  it("never caches failed reads or failed writes and fences racing stale reads", async () => {
    const backing = new Map<string, string>([["k", "v1"]]);
    const firstRead = Promise.withResolvers<string | null>();
    let reads = 0;
    const getItem = vi.fn(async (key: string) => {
      reads += 1;
      if (reads === 1) return firstRead.promise;
      if (reads === 2) throw new Error("Keychain locked");
      return backing.get(key) ?? null;
    });
    let failWrite = false;
    const cached = createKeychainReadCache({
      getItem,
      setItem: async (key, value) => {
        if (failWrite) throw new Error("write denied");
        backing.set(key, value);
      },
      removeItem: async (key) => {
        backing.delete(key);
      },
    });

    // Racing write supersedes in-flight read so stale v1 cannot poison the cache.
    const staleRead = cached.getItem("k");
    await cached.setItem("k", "v2");
    firstRead.resolve("v1");
    await staleRead;
    expect(await cached.getItem("k")).toBe("v2");

    // Failed read is never cached.
    cached.invalidate("k");
    await expect(cached.getItem("k")).rejects.toThrow("Keychain locked");
    expect(await cached.getItem("k")).toBe("v2");

    // Failed write invalidates without caching unpersisted value.
    failWrite = true;
    await expect(cached.setItem("k", "unpersisted")).rejects.toThrow("write denied");
    expect(await cached.getItem("k")).toBe("v2");
  });
});
