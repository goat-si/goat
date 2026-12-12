// @vitest-environment jsdom
// P15: a desktop thread popout is a second window on the same localStorage. The other window is played here by writing
// the stored drafts directly and sending the storage event the browser sends to every other window of the origin.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  __resetComposerDraftStoreForTests,
  clearComposerDraft,
  COMPOSER_DRAFTS_STORAGE_KEY,
  flushComposerDraftPersistence,
  getComposerDraft,
  setComposerDraftText,
} from "./composerDraftStore.ts";

const entry = (text: string, updatedAt = 1) => ({ text, largePastes: [], updatedAt });
function otherWindowWrites(byKey: Record<string, ReturnType<typeof entry>>, notify = true) {
  const value = JSON.stringify({ version: 1, byKey });
  window.localStorage.setItem(COMPOSER_DRAFTS_STORAGE_KEY, value);
  if (notify) window.dispatchEvent(new StorageEvent("storage", { key: COMPOSER_DRAFTS_STORAGE_KEY, newValue: value, storageArea: window.localStorage }));
}
const stored = (): Record<string, { text: string }> =>
  (JSON.parse(window.localStorage.getItem(COMPOSER_DRAFTS_STORAGE_KEY) ?? '{"byKey":{}}') as { byKey: Record<string, { text: string }> }).byKey;

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests({ clearStorage: true });
});
afterEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests({ clearStorage: true });
});

describe("composer drafts across the main window and a thread popout", () => {
  it("shows the draft typed in the popout once it docks back, and keeps it through this window's next write", () => {
    otherWindowWrites({ "thread:t-pop": entry("typed in the popout") });
    expect(getComposerDraft("thread:t-pop").text).toBe("typed in the popout");
    setComposerDraftText("thread:t-main", "typed here");
    flushComposerDraftPersistence();
    expect(stored()).toMatchObject({ "thread:t-pop": { text: "typed in the popout" }, "thread:t-main": { text: "typed here" } });
  });

  it("never puts back a draft the other window sent", () => {
    setComposerDraftText("thread:t-sent", "sent from the popout");
    flushComposerDraftPersistence();
    otherWindowWrites({});
    expect(getComposerDraft("thread:t-sent").text).toBe("");
    setComposerDraftText("thread:t-main", "next");
    flushComposerDraftPersistence();
    expect(Object.keys(stored())).toEqual(["thread:t-main"]);
  });

  it("keeps this window's unsaved edit when the other window writes first, and the other's draft when it writes later", () => {
    setComposerDraftText("thread:t-main", "not written yet");
    otherWindowWrites({ "thread:t-pop": entry("popout draft") });
    expect(getComposerDraft("thread:t-main").text).toBe("not written yet");
    // The other window writes again before its storage event arrives: this window's write still keeps that draft.
    otherWindowWrites({ "thread:t-pop": entry("popout draft, edited") }, false);
    flushComposerDraftPersistence();
    expect(stored()).toMatchObject({ "thread:t-main": { text: "not written yet" }, "thread:t-pop": { text: "popout draft, edited" } });
    clearComposerDraft("thread:t-main");
    // P14-6: a clear is written in the next idle period, not in the call (flushed here).
    flushComposerDraftPersistence();
    expect(Object.keys(stored())).toEqual(["thread:t-pop"]);
  });

  it("leaves the other window's draft alone after a clear here that found nothing (an attachment-only send)", () => {
    // This window sends with an empty draft: the clear changes nothing.
    clearComposerDraft("thread:t-pop");
    otherWindowWrites({ "thread:t-pop": entry("typed in the popout") });
    setComposerDraftText("thread:t-main", "typed here");
    flushComposerDraftPersistence();
    expect(stored()).toMatchObject({ "thread:t-pop": { text: "typed in the popout" }, "thread:t-main": { text: "typed here" } });
    expect(getComposerDraft("thread:t-pop").text).toBe("typed in the popout");
  });

  it("ignores storage events for other keys", () => {
    setComposerDraftText("thread:t-main", "kept");
    window.dispatchEvent(new StorageEvent("storage", { key: "goat2:something-else", newValue: "{}", storageArea: window.localStorage }));
    expect(getComposerDraft("thread:t-main").text).toBe("kept");
  });
});
