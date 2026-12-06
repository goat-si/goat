// @vitest-environment jsdom
import { act, createElement, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { openGoat2BrowserTab, useGoat2BrowserTabsStore } from "../../previewStateStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import { __resetComposerTriggerCachesForTests, type WorkspacePathSearchPort } from "./useComposerTriggerSources.ts";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const SAMPLE_PROVIDERS = [{ instanceId: "codex", driver: "codex", displayName: "Codex", enabled: true, probe: { status: "ready", models: [{ slug: "gpt-5.4", name: "GPT-5.4", shortName: "GPT-5.4", isCustom: false, isLegacy: false, capabilities: null }] } }] as unknown as ServerProviderEntry[];
const SAMPLE_CARDS = { "t-active": { id: "t-active", kind: "user", title: "Active thread", updatedAt: "2026-11-30T10:00:00Z", engine: { cwd: "/repo" } }, "t-other": { id: "t-other", kind: "user", title: "Auth refactor", updatedAt: "2026-11-30T09:00:00Z", engine: { cwd: "/repo" } } } as unknown as Record<string, ThreadCard>;
function createStubPathPort(): WorkspacePathSearchPort { return { async search({ query }) { return { entries: "src/App.tsx".toLowerCase().includes(query.toLowerCase()) ? [{ path: "src/App.tsx", kind: "file" as const }] : [], truncated: false }; } }; }
function typeIntoComposer(handle: ComposerEditorHandle | null, text: string) { act(() => handle!.insertText(text)); }
beforeEach(() => { window.localStorage.clear(); __resetComposerTriggerCachesForTests(); useGoat2BrowserTabsStore.setState({ byThreadKey: {} }); if (!window.matchMedia) Object.defineProperty(window, "matchMedia", { value: () => ({ matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent() { return false; } }) }); host = document.createElement("div"); document.body.appendChild(host); root = createRoot(host); });
afterEach(() => { act(() => root.unmount()); host.remove(); document.querySelectorAll("body > [data-v1-portal]").forEach((el) => el.remove()); vi.useRealTimers(); vi.restoreAllMocks(); });
describe("composer picker selection matrix", () => {
  it.each(["Enter", "Tab", "Click"] as const)("inserts each picker chip via %s without submitting", async (method) => {
    openGoat2BrowserTab(rightPanelThreadRef("t-active"), "tab-1", "https://docs.example.com/guide");
    useGoat2BrowserTabsStore.setState((state) => {
      const key = Object.keys(state.byThreadKey)[0]!;
      const current = state.byThreadKey[key]!;
      return { byThreadKey: { ...state.byThreadKey, [key]: { ...current, tabs: { ...current.tabs, "tab-1": { tabId: "tab-1", url: "https://docs.example.com/guide", title: "Docs Guide", favicon: null } } } } };
    });
    let handle: ComposerEditorHandle | null = null;
    let triggers!: ReturnType<typeof useComposerTriggers>;
    let value = "";
    const submit = vi.fn();
    const pathPort = createStubPathPort();
    const providerSkills = [{ name: "cxc-loop", path: "/repo/cxc-loop/SKILL.md", enabled: true }];
    const catalogSkills = [{ name: "catalog-skill", source: "workspace" as const, path: "/repo/catalog-skill" }];
    const pullRequests = [{ number: 123, title: "Fix picker", url: "https://github.com/org/repo/pull/123" }];
    function Harness() {
      const [text, setText] = useState("");
      const ref = useRef<ComposerEditorHandle | null>(null);
      triggers = useComposerTriggers({ cwd: "/repo", threadId: "t-active", providers: SAMPLE_PROVIDERS, sideChatAvailable: true, canFork: true, editorRef: ref, pathSearchPort: pathPort, cardsOverride: SAMPLE_CARDS, providerDriver: "codex", providerSkills, composerSkillsOverride: catalogSkills, pullRequests });
      return createElement("div", null,
        createElement(ComposerTriggerMenu, { open: triggers.open, triggerKind: triggers.trigger?.kind ?? null, items: triggers.items, highlightedIndex: triggers.highlightedIndex, isLoading: triggers.isLoading, emptyMessage: triggers.emptyMessage, onHighlightIndex: triggers.setHighlightedIndex, onSelect: triggers.selectItem, onDismiss: triggers.dismiss }),
        createElement(ComposerPromptEditor, { ref: (instance) => { ref.current = instance; handle = instance; }, value: text, placeholder: "Message", sendShortcut: "enter", onChange: (next) => { value = next; setText(next); }, onSubmit: submit, onTriggerEvent: triggers.onTriggerEvent, onEditorKeyDown: triggers.onEditorKeyDown }));
    }
    await act(async () => root.render(createElement(Harness)));
    const textbox = host.querySelector<HTMLElement>('[role="textbox"]')!;
    const cases = [
      ["$cxc-loop", "skill", "cxc-loop", "skill", "$cxc-loop"],
      ["$catalog-skill", "skill", "catalog-skill", "skill", "$catalog-skill"],
      ["@App", "path", "src/App.tsx", "mention", "[App.tsx](src/App.tsx)"],
      ["@Docs", "tab", "tab-1", "tab", "[Docs Guide](https://docs.example.com/guide)"],
      ["#123", "pull-request", "123", "tab", "[#123 Fix picker](https://github.com/org/repo/pull/123)"],
      ["@Auth", "thread", "t-other", "thread", "[Thread: Auth refactor](thread:t-other)"],
      ["@gpt", "model", "gpt-5.4", "model", "model:codex/gpt-5.4"],
    ] as const;
    for (const [query, kind, identifier, chip, expected] of cases) {
      act(() => handle!.setValue(""));
      typeIntoComposer(handle, query);
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 180)); });
      const index = triggers.items.findIndex((item) => item.kind === kind && JSON.stringify(item).includes(identifier));
      expect(index, `${query}: ${JSON.stringify(triggers.items)}`).toBeGreaterThanOrEqual(0);
      act(() => triggers.setHighlightedIndex(index));
      if (method === "Click") {
        const item = triggers.items[index]!;
        const option = document.querySelector<HTMLElement>(`[data-composer-item-id="${item.id}"]`)!;
        expect(option).not.toBeNull();
        await act(async () => option.click());
      } else {
        const event = new KeyboardEvent("keydown", { key: method, bubbles: true, cancelable: true });
        await act(async () => textbox.dispatchEvent(event));
        expect(event.defaultPrevented).toBe(true);
      }
      expect(host.querySelector(`[data-composer-chip="${chip}"]`), query).not.toBeNull();
      expect(value).toBe(`${expected} `);
      expect(value).not.toContain("goat-context://");
      expect(submit).not.toHaveBeenCalled();
    }
    vi.useRealTimers();
  });
});
