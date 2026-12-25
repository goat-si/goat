// @vitest-environment jsdom
import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerPinnedSkillChips } from "../components/chat/ComposerFooterControls.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import type { ComposerSkillTriggerItem } from "./composerSkillSlashSources.ts";
import { pinnedSkillStore, togglePinnedSkill } from "./pinnedSkills.ts";

const skill = (name: string): ComposerSkillTriggerItem => ({
  id: "skill:global:" + name, kind: "skill", category: "Global & Workspace", name, displayName: name, sourceKind: "goat", label: name, description: "",
});
let root: Root, box: HTMLDivElement;
beforeEach(() => {
  setWebLocaleForTest("en");
  localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage", { key: null }));
  box = document.body.appendChild(document.createElement("div"));
  root = createRoot(box);
});
afterEach(async () => { await act(async () => root.unmount()); document.body.innerHTML = ""; setWebLocaleForTest(null); });

const menu = (onSelect = vi.fn()) => act(async () => root.render(
  <ComposerTriggerMenu open triggerKind="slash-command" items={["a", "b", "c", "d"].map(skill)} highlightedIndex={0} isLoading={false} emptyMessage="" onHighlightIndex={vi.fn()} onSelect={onSelect} onDismiss={vi.fn()} />));
const pinOf = (name: string) => document.querySelector<HTMLElement>('[data-skill-pin="skill:global:' + name + '"]')!;

describe("pinning in the menu", () => {
  it("pins from the row without choosing the skill or moving focus", async () => {
    const onSelect = vi.fn();
    await menu(onSelect);
    const editor = document.body.appendChild(document.createElement("textarea"));
    editor.focus();
    const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    await act(async () => { pinOf("a").dispatchEvent(down); pinOf("a").click(); });
    expect(down.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(editor);
    expect(onSelect).not.toHaveBeenCalled();
    expect(pinnedSkillStore.get().map((p) => p.name)).toEqual(["a"]);
    expect(document.querySelector("[data-skill-pin-status]")?.textContent).toBe("a pinned");
  });

  it("keeps the pin out of the listbox's roles and names the key on the option", async () => {
    await menu();
    expect(pinOf("a").getAttribute("aria-hidden")).toBe("true");
    expect(pinOf("a").closest("button")?.getAttribute("role") ?? "option").toBe("option");
    expect(document.querySelector('[role="option"]')?.getAttribute("aria-keyshortcuts")).toBe("Alt+P");
    expect(document.querySelector('[role="listbox"] [data-skill-pin-status]')).toBeNull();
  });

  it("refuses a fourth and says why", async () => {
    for (const name of ["a", "b", "c"]) togglePinnedSkill(skill(name));
    await menu();
    await act(async () => { pinOf("d").click(); });
    expect(pinnedSkillStore.get()).toHaveLength(3);
    expect(document.querySelector("[data-skill-pin-status]")?.textContent).toBe("3 skills are pinned. Unpin one first.");
  });
});

describe("footer chips", () => {
  const editor = (value: string) => {
    const ref = createRef<ComposerEditorHandle>() as { current: ComposerEditorHandle | null };
    const insertChips = vi.fn(), focus = vi.fn();
    ref.current = { getValue: () => value, insertChips, focus } as unknown as ComposerEditorHandle;
    return { ref, insertChips, focus };
  };
  const pins = [{ id: "skill:global:code-review", name: "code-review", label: "Code review" }];

  it("inserts the skill with one click, and draws nothing without pins", async () => {
    const { ref, insertChips } = editor("");
    await act(async () => root.render(<ComposerPinnedSkillChips skills={pins} editorRef={ref} />));
    await act(async () => { box.querySelector<HTMLElement>('[data-pinned-skill="code-review"]')!.click(); });
    expect(insertChips).toHaveBeenCalledExactlyOnceWith([{ type: "composer-skill", attrs: { name: "code-review", label: "Code review", source: "$code-review" } }]);
    await act(async () => root.render(<ComposerPinnedSkillChips skills={[]} editorRef={ref} />));
    expect(box.innerHTML).toBe("");
  });

  it("does not add a skill the draft already names", async () => {
    const { ref, insertChips, focus } = editor("$code-review please");
    await act(async () => root.render(<ComposerPinnedSkillChips skills={pins} editorRef={ref} />));
    await act(async () => { box.querySelector<HTMLElement>("[data-pinned-skill]")!.click(); });
    expect(insertChips).not.toHaveBeenCalled();
    expect(focus).toHaveBeenCalledOnce();
  });
});
