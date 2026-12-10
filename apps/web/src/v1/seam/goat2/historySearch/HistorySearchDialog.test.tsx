// @vitest-environment jsdom
// W4-1 History search dialog: scope tabs, role and date filters, and several hits with their neighbouring messages.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadSearchHit } from "@goat2/contracts-rs";

const searchThreads = vi.fn();
vi.mock("../../../../host/HostProvider.tsx", () => ({
  useOptionalHostClient: () => ({ searchThreads }),
  useHostSelector: () => null,
}));
vi.mock("@tanstack/react-router", () => ({ useNavigate: () => vi.fn() }));

const { HistorySearchDialogHost } = await import("./HistorySearchDialog.tsx");
const { closeHistorySearch, openHistorySearch } = await import("./historySearch.ts");
const { setWebLocaleForTest } = await import("../../../../i18n/index.ts");
const { V1Boundary } = await import("../surfaces");

const hit = (messageId: string, snippet: string): ThreadSearchHit => ({
  threadId: "t1",
  title: "Release thread",
  status: "idle",
  updatedAt: "2026-12-09T00:00:00Z",
  archived: false,
  source: "user",
  snippet,
  messageId,
  messageCreatedAt: "2026-12-09T00:00:00Z",
  context: {
    before: [{ messageId: messageId + "-b", role: "assistant", createdAt: "2026-12-08T00:00:00Z", text: "before " + snippet }],
    after: [{ messageId: messageId + "-a", role: "assistant", createdAt: "2026-12-09T01:00:00Z", text: "after " + snippet }],
  },
});

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  });
  setWebLocaleForTest("en");
  vi.useFakeTimers();
  searchThreads.mockReset();
  searchThreads.mockResolvedValue({
    ok: true,
    value: { matches: [hit("m2", "deploy two"), hit("m1", "deploy one")], total: 2, hasMore: false, nextOffset: null, truncated: false, indexComplete: true },
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => closeHistorySearch());
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
  setWebLocaleForTest(null);
});

/** Wait out the dialog's debounce and let the answer land. */
async function settle() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(200);
  });
}

function q<T extends Element>(selector: string): T {
  const found = document.body.querySelector<T>(selector);
  if (!found) throw new Error("missing " + selector);
  return found;
}

function setDate(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  setter.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("History search dialog (W4-1)", () => {
  it("switches scope, filters by role and date, and shows each hit with its neighbours", async () => {
    await act(async () => root.render(<V1Boundary><HistorySearchDialogHost /></V1Boundary>));
    await act(async () => openHistorySearch({ threadId: "t1", projectId: "p1", query: "deploy" }));
    await settle();
    expect(searchThreads).toHaveBeenLastCalledWith(expect.objectContaining({ query: "deploy", scope: "thread", threadId: "t1" }));

    // Several hits of one thread, each between the messages before and after it.
    const hits = Array.from(document.body.querySelectorAll("[data-history-hit]")).map((b) => b.textContent);
    expect(hits).toHaveLength(2);
    expect(hits[0]).toContain("before deploy two");
    expect(hits[0]).toContain("deploy two");
    expect(hits[0]).toContain("after deploy two");

    await act(async () => q<HTMLButtonElement>('[data-history-scope="subtree"]').click());
    await settle();
    expect(searchThreads).toHaveBeenLastCalledWith(expect.objectContaining({ scope: "subtree", threadId: "t1" }));
    expect(searchThreads.mock.lastCall?.[0]).not.toHaveProperty("roles");

    await act(async () => q<HTMLButtonElement>('[data-history-role="user"]').click());
    await settle();
    expect(searchThreads).toHaveBeenLastCalledWith(expect.objectContaining({ scope: "subtree", roles: ["user"] }));

    await act(async () => setDate(q<HTMLInputElement>("[data-history-since]"), "2026-12-01"));
    await settle();
    expect(searchThreads).toHaveBeenLastCalledWith(
      expect.objectContaining({ scope: "subtree", roles: ["user"], since: "2026-12-01" }),
    );

    // Dates out of order search nothing and say why.
    const calls = searchThreads.mock.calls.length;
    await act(async () => setDate(q<HTMLInputElement>("[data-history-until]"), "2026-11-30"));
    await settle();
    expect(searchThreads.mock.calls.length).toBe(calls);
    expect(q('[role="alert"]').textContent).toBe("The start date is after the end date.");

    // Clear drops every filter and searches again.
    await act(async () => q<HTMLButtonElement>("[data-history-clear-filters]").click());
    await settle();
    const last = searchThreads.mock.lastCall?.[0];
    expect(last).toMatchObject({ scope: "subtree", threadId: "t1" });
    expect(last).not.toHaveProperty("roles");
    expect(last).not.toHaveProperty("since");
    expect(last).not.toHaveProperty("until");
  });
});
