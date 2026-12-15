// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { MemoryFileEntry } from "../../host/memory.ts";
import { MemoryFileTree } from "./MemoryFileTree.tsx";
import { memoryFileRowLabel } from "./memoryViewModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
});

const entry = (path: string, extra: Partial<MemoryFileEntry> = {}): MemoryFileEntry => ({
  path,
  kind: "project",
  bytes: 140,
  revision: "rev-1",
  updatedAt: "2026-12-02T04:00:00Z",
  synced: true,
  virtualMerged: false,
  hasConflict: false,
  ...extra,
});

describe("memoryFileRowLabel", () => {
  it("leads with the human title and keeps the file name as the second line", () => {
    const label = memoryFileRowLabel(
      entry("projects/0b6f4c1e-1111.md", {
        title: "GOAT 2 데스크톱",
        summary: "배포는 lidge에서 실행한다.",
      }),
      "0b6f4c1e-1111.md",
    );
    expect(label).toEqual({
      primary: "GOAT 2 데스크톱",
      secondary: "0b6f4c1e-1111.md",
      tooltip: "projects/0b6f4c1e-1111.md\n배포는 lidge에서 실행한다.",
      titled: true,
    });
  });

  it("falls back to the file name and drops a subtitle the file name already shows", () => {
    expect(
      memoryFileRowLabel(entry("episodic/2026-12-06.md", { subtitle: "2026-12-06" }), "2026-12-06.md"),
    ).toEqual({
      primary: "2026-12-06.md",
      secondary: null,
      tooltip: "episodic/2026-12-06.md",
      titled: false,
    });
    expect(
      memoryFileRowLabel(
        entry("bots/bot_ops/routines/nightly.md", { title: "Nightly", subtitle: "Ops bot" }),
        "bot_ops/routines/nightly.md",
      ).secondary,
    ).toBe("bot_ops/routines/nightly.md · Ops bot");
    expect(memoryFileRowLabel(entry("concepts/a.md", { title: "  " }), "a.md").titled).toBe(false);
  });
});

describe("MemoryFileTree labels", () => {
  it("shows titles first and the raw path as tooltip and second line", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const files = [
      entry("projects/0b6f4c1e-1111.md", { title: "GOAT 2 데스크톱", summary: "배포 메모" }),
      entry("projects/plain.md"),
    ];
    act(() => {
      root.render(
        <MemoryFileTree
          files={files}
          selectedPath={null}
          loading={false}
          expandedFolders={new Set(["projects"])}
          onToggleFolder={() => undefined}
          onSelectFile={() => undefined}
        />,
      );
    });
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });
    const titled = container.querySelector<HTMLButtonElement>(
      '[data-memory-file-item="projects/0b6f4c1e-1111.md"]',
    );
    expect(titled).not.toBeNull();
    expect(titled?.querySelector('[data-memory-file-label="title"]')?.textContent).toBe(
      "GOAT 2 데스크톱",
    );
    expect(titled?.querySelector("[data-memory-file-secondary]")?.textContent).toBe(
      "0b6f4c1e-1111.md",
    );
    expect(titled?.getAttribute("aria-description")).toBe("projects/0b6f4c1e-1111.md\n배포 메모");
    const plain = container.querySelector('[data-memory-file-item="projects/plain.md"]');
    expect(plain?.querySelector('[data-memory-file-label="path"]')?.textContent).toBe("plain.md");
    expect(plain?.querySelector("[data-memory-file-secondary]")).toBeNull();
  });
});

describe("Memory v3 folders", () => {
  it("filters people by kinds present and keeps private pages under bots", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(<MemoryFileTree files={[
      entry("entities/one.md", { kind: "entity", entityKind: "person" }),
      entry("entities/two.md", { kind: "entity", entityKind: "org" }),
      entry("bots/one/entities/private.md", { kind: "entity", entityKind: "person" }),
    ]} selectedPath={null} loading={false} expandedFolders={new Set(["entities/", "bots/", "bots/one/"])} onToggleFolder={() => undefined} onSelectFile={() => undefined} />));
    cleanups.push(() => { act(() => root.unmount()); container.remove(); });
    const people = container.querySelector('[data-memory-tree-group="people"]')!;
    const bot = container.querySelector('[data-memory-tree-group="bots"]')!;
    expect(bot.querySelector('[data-memory-file-item="bots/one/entities/private.md"]')).not.toBeNull();
    const person = Array.from(people.querySelectorAll("button")).find((button) => button.textContent === "Person");
    expect(person).toBeDefined();
    expect(people.textContent).not.toContain("School");
    act(() => person!.click());
    expect(people.querySelector('[data-memory-file-item="entities/one.md"]')).not.toBeNull();
    expect(people.querySelector('[data-memory-file-item="entities/two.md"]')).toBeNull();
  });
});

it.each(["38ad751d-d84f-a82d-eabc-111111111111", "project_38ad751dd84fa82deabc111111111111"])(
  "hides legacy project ID %s and ignores work/ disclosure", (id) => {
    const files = Array.from({ length: 32 }, (_, index) =>
      entry(`projects/${id}/part-${index + 2}.md`, { title: `${id} (part ${index + 2})`, subtitle: id }),
    );
    const container = document.createElement("div");
    const root = createRoot(container);
    cleanups.push(() => act(() => root.unmount()));
    const show = (...keys: string[]) => act(() => root.render(
      <MemoryFileTree files={files} selectedPath={null} loading={false}
        expandedFolders={new Set(keys)} onToggleFolder={() => undefined} onSelectFile={() => undefined} />,
    ));
    show("work/");
    expect(container.querySelector("[aria-expanded]")?.getAttribute("aria-expanded")).toBe("false");
    show("projects/", `projects/${id}/`);
    expect(container.querySelectorAll("[data-memory-file-item]")).toHaveLength(32);
    expect(container.textContent).not.toContain(id);
    expect(container.textContent).toContain("Part 14");
  },
);
