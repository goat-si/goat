// sideChatDrafts.ts: a side chat's unsent text survives its tab unmounting, per side thread, until sent or closed.
import { afterEach, expect, it } from "vitest";
import { clearSideChatDrafts, setSideChatDraft, useSideChatDrafts } from "./sideChatDrafts";

afterEach(() => useSideChatDrafts.setState({ byThread: {} }));

it("keeps one draft per side thread, updates from the current text, and drops empty or closed ones", () => {
  setSideChatDraft("side-1", "first question");
  setSideChatDraft("side-2", "other");
  setSideChatDraft("side-1", (current) => current + "?");
  expect(useSideChatDrafts.getState().byThread).toEqual({ "side-1": "first question?", "side-2": "other" });
  // Sent: the composer empties its draft, which removes the entry.
  setSideChatDraft("side-2", "");
  expect(useSideChatDrafts.getState().byThread).toEqual({ "side-1": "first question?" });
  // Closed: the tab's side chat is archived and its draft goes.
  clearSideChatDrafts(["side-1", "side-9"]);
  expect(useSideChatDrafts.getState().byThread).toEqual({});
});
