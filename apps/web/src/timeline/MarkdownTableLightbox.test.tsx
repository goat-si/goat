// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { waitFor } from "../bot-home/botHomeAppHarness.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { MarkdownTable } from "../components/chat/MarkdownTable.tsx";

vi.mock("gt-react", async (original) => ({ ...await original<typeof import("gt-react")>(), useGT: () => (value: string) => value }));

let root: Root, box: HTMLDivElement;
const write = vi.fn(async (_: string) => {});
beforeEach(async () => {
  setWebLocaleForTest("en");
  write.mockClear();
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: write } });
  box = document.body.appendChild(document.createElement("div"));
  root = createRoot(box);
  await act(async () => root.render(<MarkdownTable><thead><tr><th>Name</th><th>Note</th></tr></thead><tbody><tr><td>Ada</td><td>a, b</td></tr></tbody></MarkdownTable>));
});
afterEach(async () => { await act(async () => root.unmount()); document.body.innerHTML = ""; setWebLocaleForTest(null); });

const click = async (el: Element | null) => { if (!el) throw new Error("missing"); await act(async () => { (el as HTMLElement).click(); }); };
const dialog = () => document.querySelector<HTMLElement>("[data-table-lightbox]");
const expand = async () => { await click(box.querySelector("[data-table-expand]")); return waitFor(dialog, "the table dialog"); };

it("opens the whole table, copies it as CSV and Markdown, and closes with Escape", async () => {
  const open = await expand();
  expect(open.getAttribute("role")).toBe("dialog");
  expect(open.querySelector("table")?.textContent).toBe("NameNoteAdaa, b");
  await click(open.querySelector('[data-table-copy="csv"]'));
  expect(write.mock.calls.at(-1)?.[0]).toContain('Ada,"a, b"');
  await click(open.querySelector('[data-table-copy="markdown"]'));
  expect(write.mock.calls.at(-1)?.[0]).toMatch(/\| Name \| Note \|/);
  await act(async () => { open.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  await waitFor(() => dialog() === null, "Escape to close it");
});

it("draws no dialog until it is asked for", () => {
  expect(dialog()).toBeNull();
  expect(box.querySelector("[data-table-expand]")?.getAttribute("aria-label")).toBe("Expand table");
});
