// @vitest-environment jsdom
// W5 S5a Library tab (PRD v3 A2): files from the loaded chat lines only, All | Media | Files, search, date groups with
// Show more, an explicit partial-scope note when older lines are not loaded, a separate Memory entry, and honest
// loading, offline and empty states (UX-STATE-01).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChatAttachment, LogLine } from "@goat2/contracts-rs";
import { item, line } from "../../host/fakeHost.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import { BotLibraryView, type BotLibraryViewProps } from "./BotLibrary.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = new Date("2026-12-03T12:05:00Z");
let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; setWebLocaleForTest(null); });

function render(props: Partial<BotLibraryViewProps> = {}) {
  setWebLocaleForTest("en");
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const all: BotLibraryViewProps = { botName: "Reviewer", view: { lines: [], hasOlder: false, caughtUp: true }, online: true, now: NOW, onOpenMemory: () => {}, ...props };
  act(() => root.render(<BotLibraryView {...all} />));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return host;
}

const att = (id: string, name: string, mimeType: string, type: "image" | "file" = mimeType.startsWith("image/") ? "image" : "file"): ChatAttachment =>
  ({ type, id, name, mimeType, sizeBytes: 2048 });

function userInput(seq: number, at: string, attachments: ChatAttachment[]): LogLine {
  return line(seq, at, { type: "input.accepted", inputId: "in-" + seq, from: { kind: "user" }, mode: "followup", text: "see", clientRequestId: "c-" + seq, attachments } as never);
}

function botMessage(seq: number, at: string, attachments: ChatAttachment[]): LogLine {
  return line(seq, at, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "i-" + seq, at, { type: "assistant_message", messageId: "m-" + seq, text: "here", attachments, streaming: false }) } as never);
}

const LINES: LogLine[] = [
  userInput(1, "2026-11-01T09:00:00Z", [att("old", "budget.csv", "text/csv")]),
  botMessage(2, "2026-12-01T09:00:00Z", [att("rep", "report.pdf", "application/pdf")]),
  userInput(3, "2026-12-03T10:00:00Z", [att("shot", "screenshot.png", "image/png")]),
];

const names = (host: HTMLElement) => [...host.querySelectorAll("[data-library-name]")].map((el) => el.textContent);

describe("BotLibraryView", () => {
  it("groups the loaded files by date, newest first, with kind, size and sender", () => {
    const host = render({ view: { lines: LINES, hasOlder: false, caughtUp: true } });
    expect([...host.querySelectorAll("[data-library-group] h4")].map((h) => h.textContent)).toEqual(["Today", "This week", "Older"]);
    expect(names(host)).toEqual(["screenshot.png", "report.pdf", "budget.csv"]);
    expect(host.querySelector('[data-library-item="rep"]')?.textContent).toContain("File · 2.0 KB · Reviewer");
    expect(host.querySelector('[data-library-item="shot"]')?.textContent).toContain("Image · 2.0 KB · You");
  });

  it("filters All | Media | Files and searches by name", () => {
    const host = render({ view: { lines: LINES, hasOlder: false, caughtUp: true } });
    const pill = (id: string) => host.querySelector<HTMLButtonElement>(`[data-library-filter="${id}"]`)!;
    expect(pill("all").getAttribute("aria-pressed")).toBe("true");
    act(() => pill("media").click());
    expect(pill("media").getAttribute("aria-pressed")).toBe("true");
    expect(names(host)).toEqual(["screenshot.png"]);
    act(() => pill("files").click());
    expect(names(host)).toEqual(["report.pdf", "budget.csv"]);
    act(() => pill("all").click());
    const search = host.querySelector<HTMLInputElement>("[data-library-search]")!;
    expect(search.getAttribute("aria-label")).toBe("Search this chat's files");
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(search, "REPORT");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(names(host)).toEqual(["report.pdf"]);
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(search, "nothing-like-this");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(host.querySelector('[data-library-state="no-match"]')?.textContent).toBe("No files match.");
  });

  it("says when older history is not loaded, and when the list is the whole loaded chat", () => {
    const partial = render({ view: { lines: LINES, hasOlder: true, caughtUp: true } });
    const note = partial.querySelector("[data-library-scope]")!;
    expect(note.getAttribute("data-library-scope")).toBe("partial");
    expect(note.getAttribute("role")).toBe("note");
    expect(note.textContent).toBe("Showing files from the part of this chat loaded here. Older messages aren't loaded, so their files may be missing.");
    cleanup?.();
    const full = render({ view: { lines: LINES, hasOlder: false, caughtUp: true } });
    expect(full.querySelector("[data-library-scope]")?.getAttribute("data-library-scope")).toBe("full");
  });

  it("caps each date group and opens the rest with Show more", () => {
    const many = Array.from({ length: 11 }, (_, i) => att("f" + i, "file-" + String(i).padStart(2, "0") + ".txt", "text/plain"));
    const host = render({ view: { lines: [userInput(1, "2026-12-03T11:00:00Z", many)], hasOlder: false, caughtUp: true } });
    expect(host.querySelectorAll("[data-library-item]")).toHaveLength(8);
    const more = host.querySelector<HTMLButtonElement>('[data-library-more="today"]')!;
    expect(more.textContent).toBe("Show 3 more");
    act(() => more.click());
    expect(host.querySelectorAll("[data-library-item]")).toHaveLength(11);
    expect(host.querySelector("[data-library-more]")).toBeNull();
  });

  it("keeps Memory as its own entry, apart from files", () => {
    const onOpenMemory = vi.fn();
    const host = render({ view: { lines: LINES, hasOlder: false, caughtUp: true }, onOpenMemory });
    const memory = host.querySelector("[data-library-memory]")!;
    expect(memory.querySelector("h3")?.textContent).toBe("Memory");
    expect(memory.querySelector("[data-library-item]")).toBeNull();
    expect(host.querySelector("[data-library-list] [data-library-memory]")).toBeNull();
    act(() => memory.querySelector<HTMLButtonElement>("[data-library-open-memory]")!.click());
    expect(onOpenMemory).toHaveBeenCalledTimes(1);
  });

  it("switches its copy to Korean from the web catalog when the language changes", async () => {
    await loadWebLocale("ko");
    const host = render({ view: { lines: [], hasOlder: false, caughtUp: true } });
    expect(host.querySelector('[data-library-state="empty"]')?.textContent).toContain("No files in this chat yet.");
    act(() => setWebLocaleForTest("ko"));
    const empty = host.querySelector('[data-library-state="empty"]')?.textContent;
    expect(empty).toContain("이 채팅에는 아직 파일이 없어요.");
    expect(empty).toContain("나 또는 Reviewer이(가) 메시지에 첨부한 파일이 여기에 표시돼요.");
    expect(host.querySelector("[data-library-memory] h3")?.textContent).toBe("메모리");
  });

  it("never shows loading as empty: loading, offline and a chat with no files each say so", () => {
    const loading = render({ view: null, online: true });
    const state = loading.querySelector("[data-library-state]")!;
    expect(state.getAttribute("data-library-state")).toBe("loading");
    expect(state.getAttribute("aria-busy")).toBe("true");
    expect(loading.querySelector("[data-library-item]")).toBeNull();
    cleanup?.();
    const offline = render({ view: null, online: false });
    expect(offline.querySelector("[data-library-state]")?.textContent).toBe("Can't reach your host. Files show here when it reconnects.");
    cleanup?.();
    const empty = render({ view: { lines: [], hasOlder: false, caughtUp: true } });
    expect(empty.querySelector('[data-library-state="empty"]')?.textContent).toContain("No files in this chat yet.");
  });

  it("treats a replay that has not caught up as partial, offline included, never as empty or the whole chat", () => {
    const replaying = render({ view: { lines: LINES, hasOlder: false, caughtUp: false } });
    expect(names(replaying)).toEqual(["screenshot.png", "report.pdf", "budget.csv"]);
    expect(replaying.querySelector("[data-library-scope]")?.getAttribute("data-library-scope")).toBe("partial");
    expect(replaying.querySelector("[data-library-scope]")?.textContent).toBe("This chat is still loading, so more files may appear.");
    cleanup?.();
    const offlinePartial = render({ view: { lines: LINES, hasOlder: false, caughtUp: false }, online: false });
    expect(names(offlinePartial)).toHaveLength(3);
    expect(offlinePartial.querySelector("[data-library-scope]")?.getAttribute("data-library-scope")).toBe("partial");
    cleanup?.();
    // Lines so far hold no file: still loading, not "No files in this chat yet".
    const noFilesYet = render({ view: { lines: [line(1, "2026-12-03T10:00:00Z", { type: "run.finished", runId: "r", outcome: "completed" } as never)], hasOlder: false, caughtUp: false } });
    expect(noFilesYet.querySelector("[data-library-state]")?.getAttribute("data-library-state")).toBe("loading");
    expect(noFilesYet.querySelector('[data-library-state="empty"]')).toBeNull();
    expect(noFilesYet.querySelector("[data-library-scope]")).toBeNull();
  });
});
