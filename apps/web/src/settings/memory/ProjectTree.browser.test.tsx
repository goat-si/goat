import "../../app.css";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { useMemoryFolders } from "./useMemoryFolders";
import { MemoryFileTree } from "./MemoryFileTree";
import type { MemoryFileEntry } from "../../host/memory";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const id = "38ad751d-d84f-a82d-eabc-111111111111";
const topics = [
  "Build cache",
  "Release checklist",
  "Sync behavior",
  "Project settings",
  "Theme tokens",
  "Search indexing",
  "Deployment notes",
  "Editor shortcuts",
  "Session restore",
  "Mobile layout",
  "Keyboard navigation",
  "Test fixtures",
];
const files: MemoryFileEntry[] = Array.from({ length: 32 }, (_, i) => ({
  path: `projects/${id}/part-${i + 2}.md`,
  kind: "project",
  bytes: 4100 + i * 197,
  revision: "r",
  updatedAt: "2026-12-14T11:30:00Z",
  synced: true,
  virtualMerged: false,
  hasConflict: false,
  title: i % 2 ? `Part ${i + 2}` : `goat2 · Part ${i + 2}`,
  subtitle: "goat2",
  summary: topics[i] ?? `Checkpoint ${i + 1}`,
}));
function Tree() {
  const [selected, setSelected] = useState<string | null>(null);
  const [folders, toggle] = useMemoryFolders("test-project-tree");
  return (
    <MemoryFileTree
      nowIso="2026-12-15T12:00:00Z"
      files={files}
      selectedPath={selected}
      onSelectFile={setSelected}
      loading={false}
      expandedFolders={folders}
      onToggleFolder={toggle}
    />
  );
}
it("project disclosures and selection", async () => {
  await page.viewport(400, 800);
  const host = document.createElement("div");
  host.dataset.settingsPage = "memory";
  host.style.cssText =
    "width:300px;height:750px;overflow:auto;padding:12px;background:var(--goat2-surface);color:var(--goat2-ink);box-sizing:border-box";
  document.body.append(host);
  const root = createRoot(host);
  try {
    act(() => root.render(<Tree />));
    const rows = () => host.querySelectorAll("[data-memory-file-item]");
    const folder = () => host.querySelector<HTMLButtonElement>("[data-memory-folder-toggle]")!;
    const project = () => host.querySelector<HTMLButtonElement>("[data-memory-project] button")!;
    expect(folder().getAttribute("aria-expanded")).toBe("false");
    expect(rows()).toHaveLength(0);
    act(() => folder().click());
    expect(project().textContent).toContain("goat2");
    expect(project().textContent).toContain("32");
    expect(rows()).toHaveLength(0);
    project().focus();
    await userEvent.keyboard("{Enter}");
    expect(rows()).toHaveLength(32);
    expect(host.textContent).not.toContain(id);
    expect(rows()[0]?.textContent).toContain("Build cache");
    act(() => (rows()[1] as HTMLElement).click());
    expect(rows()[1]?.getAttribute("aria-current")).toBe("true");
    expect(host.scrollWidth).toBe(host.clientWidth);
    project().blur();
    act(() => folder().click());
    act(() => root.render(<Tree key="remount" />));
    expect(rows()).toHaveLength(0);
    const input = host.querySelector("input")!;
    await userEvent.fill(input, "checklist");
    expect(rows()).toHaveLength(1);
    await userEvent.fill(input, "");
    expect(rows()).toHaveLength(0);
    act(() => folder().click());
    expect(rows()).toHaveLength(32);
    act(() => project().click());
    act(() => root.render(<Tree key="second-remount" />));
    expect(folder().getAttribute("aria-expanded")).toBe("true");
    expect(project().getAttribute("aria-expanded")).toBe("false");
  } finally {
    act(() => root.unmount());
    localStorage.removeItem("goat2.memory.folders.v1.test-project-tree");
    host.remove();
  }
});
