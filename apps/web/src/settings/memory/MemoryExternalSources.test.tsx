// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MemoryExternalSources } from "./MemoryExternalSources.tsx";
import { memoryExternalSources, memoryExternalSourceAdd, memoryExternalSourceRemove } from "../../host/memory.ts";

vi.mock("../../host/memory.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../host/memory.ts")>()),
  memoryExternalSources: vi.fn(),
  memoryExternalSourceAdd: vi.fn(),
  memoryExternalSourceRefresh: vi.fn(),
  memoryExternalSourceRemove: vi.fn(),
}));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const client = {} as Parameters<typeof memoryExternalSources>[0];
const skipped = { tooLarge: 0, secret: 0, denied: 0, symlink: 0, unreadable: 0, forgotten: 0, truncated: false };
const sources = (["ready", "indexing", "error", "missing"] as const).map((state) => ({ id: state, label: state, path: "/folder", addedAt: "2026-01-01", state, fileCount: 2, indexedBytes: 1, skipped, ...(state === "missing" ? { error: "external_source_missing" } : {}) }));
let cleanup = () => {};
afterEach(() => { cleanup(); vi.resetAllMocks(); });
async function render() {
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  await act(async () => { root.render(<MemoryExternalSources client={client} transport={null} />); });
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  return container;
}
describe("external sources", () => {
  it("shows every state and confirms removal", async () => {
    vi.mocked(memoryExternalSources).mockResolvedValue({ ok: true, value: { supported: true, sources } });
    vi.mocked(memoryExternalSourceRemove).mockResolvedValue({ ok: true, value: { supported: true, sources: sources.slice(1) } });
    const node = await render();
    for (const state of ["Ready", "Indexing", "Error", "Missing"]) expect(node.textContent).toContain(state);
    expect(node.textContent).toContain("The folder was not found.");
    expect(node.textContent).not.toContain("The external folder operation failed.");
    const row = node.querySelector('[data-memory-external-source="ready"]')!;
    const remove = Array.from(row.querySelectorAll("button")).find((b) => b.textContent === "Remove")!;
    act(() => remove.click());
    expect(node.textContent).toContain("Removes it from memory search. Files in the folder are not changed.");
    expect(memoryExternalSourceRemove).not.toHaveBeenCalled();
    await act(async () => { (row.querySelector('[role="alertdialog"] button') as HTMLButtonElement).click(); });
    expect(memoryExternalSourceRemove).toHaveBeenCalledTimes(1);
  });
  it("explains unsupported hosts and an add error", async () => {
    vi.mocked(memoryExternalSources).mockResolvedValueOnce({ ok: true, value: { supported: false, sources: [] } });
    const node = await render();
    expect(node.textContent).toContain("External folders are unavailable on this machine.");
    cleanup(); cleanup = () => {};
    vi.mocked(memoryExternalSources).mockResolvedValueOnce({ ok: true, value: { supported: true, sources: [] } });
    vi.mocked(memoryExternalSourceAdd).mockResolvedValue({ ok: false, kind: "failed", message: "failed", reason: "external_source_not_absolute" });
    const next = await render();
    const input = next.querySelector("input")!;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => { setter.call(input, "relative"); input.dispatchEvent(new Event("input", { bubbles: true })); });
    await act(async () => { next.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(next.textContent).toContain("Enter an absolute folder path.");
  });
  it("explains a folder that cannot be read and keeps its file count (#5758)", async () => {
    const unreadable = { ...sources[0]!, id: "locked", label: "locked", state: "error" as const, fileCount: 1, error: "external_source_unreadable" };
    vi.mocked(memoryExternalSources).mockResolvedValue({ ok: true, value: { supported: true, sources: [unreadable] } });
    const node = await render();
    const row = node.querySelector('[data-memory-external-source="locked"]')!;
    expect(row.textContent).toContain("Error");
    expect(row.textContent).toContain("GOAT can't read this folder. Its indexed files are kept; check the folder's permissions, then refresh.");
    expect(row.textContent).not.toContain("The external folder operation failed.");
  });
});
