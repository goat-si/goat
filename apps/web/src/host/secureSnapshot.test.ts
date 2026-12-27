// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { snapshotStorage } from "./secureSnapshot.ts";

describe("snapshotStorage (secureSnapshot)", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("encrypts and decrypts payloads and dirty-skips unchanged writes", () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const store = snapshotStorage("scope-a", "cred-secret");
    const payload = JSON.stringify({ cards: { a: { id: "a" } }, bots: {} });

    store.setItem("goat2.cards.v2.scope-a", payload);
    expect(setItem).toHaveBeenCalledTimes(1);
    expect(store.getItem("goat2.cards.v2.scope-a")).toBe(payload);

    // Identical plaintext must dirty-skip ChaCha20 encryption and localStorage.setItem.
    store.setItem("goat2.cards.v2.scope-a", payload);
    expect(setItem).toHaveBeenCalledTimes(1);

    // A fresh store that loads the stored value seeds its digest and skips an identical write-back.
    const reloaded = snapshotStorage("scope-a", "cred-secret");
    expect(reloaded.getItem("goat2.cards.v2.scope-a")).toBe(payload);
    reloaded.setItem("goat2.cards.v2.scope-a", payload);
    expect(setItem).toHaveBeenCalledTimes(1);

    // Changed plaintext writes again.
    const updated = JSON.stringify({ cards: { a: { id: "a" }, b: { id: "b" } }, bots: {} });
    reloaded.setItem("goat2.cards.v2.scope-a", updated);
    expect(setItem).toHaveBeenCalledTimes(2);
    expect(reloaded.getItem("goat2.cards.v2.scope-a")).toBe(updated);

    // Removing the key clears the cached digest so writing the same plaintext afterwards writes again.
    reloaded.removeItem("goat2.cards.v2.scope-a");
    reloaded.setItem("goat2.cards.v2.scope-a", updated);
    expect(setItem).toHaveBeenCalledTimes(3);

    setItem.mockRestore();
  });
});
