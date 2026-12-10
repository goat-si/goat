// @vitest-environment jsdom
// sideChatDrafts.ts: a side chat's unsent text survives its tab unmounting, per side thread, until sent or closed.
import { afterEach, expect, it } from "vitest";
import { clearSideChatDrafts, setSideChatDraft } from "./sideChatDrafts";

import { __resetComposerDraftStoreForTests, getComposerDraft } from "../composer/composerDraftStore";

afterEach(() => __resetComposerDraftStoreForTests({ clearStorage: true }));

it("keeps one draft per side thread, updates from the current text, and drops empty or closed ones", () => {
  setSideChatDraft("side-1", "first question");
  setSideChatDraft("side-2", "other");
  setSideChatDraft("side-1", (current) => current + "?");
  __resetComposerDraftStoreForTests();
  expect(getComposerDraft("side-1").text).toBe("first question?");
  expect(getComposerDraft("side-2").text).toBe("other");
  // Sent: the composer empties its draft, which removes the entry.
  setSideChatDraft("side-2", "");
  expect(getComposerDraft("side-2").text).toBe("");
  // Closed: the tab's side chat is archived and its draft goes.
  clearSideChatDrafts(["side-1", "side-9"]);
  expect(getComposerDraft("side-1").text).toBe("");
});
