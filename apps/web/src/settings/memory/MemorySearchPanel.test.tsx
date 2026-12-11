// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { MemorySearchPanel } from "./MemorySearchPanel.tsx";

it("shows external provenance and does not open an external search hit as a memory file", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const select = vi.fn();
  await act(async () => root.render(<MemorySearchPanel
    query="report" activeQuery="report" scope="all" loading={false} error={null}
    result={{ query: "report", incomplete: false, incompleteReasons: [], scannedFiles: 1, hits: [{
      path: "external/src-1/report.md", kind: "external", line: 1, endLine: 1, excerpt: "Report excerpt",
      matchKind: "exact", score: 1, revision: "1", updatedAt: "2026-12-12T00:00:00Z",
      externalSource: { sourceId: "src-1", label: "Notes" },
    }] }}
    onQueryChange={() => {}} onScopeChange={() => {}} onSubmit={() => {}} onClear={() => {}} onSelectFile={select}
  />));
  const hit = container.querySelector<HTMLButtonElement>("[data-memory-search-hit]");
  expect(hit?.disabled).toBe(true);
  expect(hit?.textContent).toContain("Notes");
  expect(hit?.textContent).toContain("Report excerpt");
  hit?.click();
  expect(select).not.toHaveBeenCalled();
  await act(async () => root.unmount());
  container.remove();
});
