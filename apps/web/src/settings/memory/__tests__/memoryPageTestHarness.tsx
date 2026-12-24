import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { expect, vi } from "vitest";
import { HostClient } from "../../../host/client.ts";
import { DEMO_NOW, demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { FakeMemory, type MemoryCommandFrame, type MemorySceneKind, type MemoryV2CommandFrame } from "../../../host/fakeMemory.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import type { CommandBody, HostFrame } from "../../../host/wire.ts";
import { MemorySettingsMain, type MemorySettingsTab } from "../../MemorySettingsPage.tsx";
import { markdownToEditorHtml, tiptapDocToMarkdown } from "../memoryMarkdownCodec.ts";

export const cleanups: Array<() => void> = [];

export async function waitForCondition(
  assertion: () => void,
  timeout = 5_000,
): Promise<void> {
  await vi.waitFor(
    async () => {
      await act(async () => {});
      assertion();
    },
    { timeout },
  );
}

export function openProjects(container: HTMLElement) {
  const toggle = container.querySelector<HTMLButtonElement>('[data-memory-folder-toggle="projects/"]');
  expect(toggle?.getAttribute("aria-expanded")).toBe("false");
  act(() => toggle?.click());
  expect(toggle?.getAttribute("aria-expanded")).toBe("true");
}

function makeFakeHost(
  scene?: MemorySceneKind,
  now: () => string = () => DEMO_NOW.toISOString(),
): {
  readonly fake: FakeHost;
  readonly client: HostClient;
  readonly memory: ReturnType<FakeHost["enableMemoryScene"]> | null;
} {
  const world = demoWorld();
  const fake = new FakeHost(world, {
    runStepMs: 60_000,
    now,
  });
  const memory = scene ? fake.enableMemoryScene(scene) : null;
  const client = new HostClient(fake, {
    outbox: memoryStorage(),
    cache: null,
    demo: scene ?? "demo",
  });
  cleanups.push(() => client.close());
  return { fake, client, memory };
}

export async function renderMemoryPage(
  scene?: MemorySceneKind,
  props: {
    readonly onOpenThread?: (threadId: string) => void;
    readonly initialTab?: MemorySettingsTab;
    readonly now?: () => string;
  } = {},
): Promise<{
  readonly container: HTMLDivElement;
  readonly root: Root;
  readonly fake: FakeHost;
  readonly client: HostClient;
  readonly memory: ReturnType<FakeHost["enableMemoryScene"]> | null;
}> {
  let fake!: FakeHost;
  let client!: HostClient;
  let memory: ReturnType<FakeHost["enableMemoryScene"]> | null = null;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });
  await act(async () => {
    const made = props.now ? makeFakeHost(scene, props.now) : makeFakeHost(scene);
    fake = made.fake;
    client = made.client;
    memory = made.memory;
    const element: ReactElement = (
      <HostProvider
        value={{
          client,
          rawTransport: fake,
          now: () => DEMO_NOW,
          desktop: false,
          build: null,
        }}
      >
        <MemorySettingsMain
          {...(props.onOpenThread ? { onOpenThread: props.onOpenThread } : {})}
          {...(props.initialTab ? { initialTab: props.initialTab } : {})}
        />
      </HostProvider>
    );
    root.render(element);
  });
  await waitForCondition(() => {
    if (!scene) {
      expect(container.querySelector("[data-memory-unavailable]")).not.toBeNull();
    } else {
      expect(container.querySelector("[data-memory-tab]")).not.toBeNull();
      if (!props.initialTab || props.initialTab === "overview") {
        expect(container.querySelector("[data-memory-markdown-body]")).not.toBeNull();
      }
    }
  });
  return { container, root, fake, client, memory };
}

export function findButton(container: ParentNode, label: string): HTMLButtonElement | null {
  const buttons = Array.from(container.querySelectorAll("button"));
  return (
    buttons.find((btn) => btn.textContent?.trim() === label) ??
    buttons.find((btn) => btn.getAttribute("aria-label") === label) ??
    null
  );
}

export function findButtonContaining(container: ParentNode, fragment: string): HTMLButtonElement | null {
  const buttons = Array.from(container.querySelectorAll("button"));
  return buttons.find((btn) => btn.textContent?.includes(fragment)) ?? null;
}

export function setNativeInputValue(
  element: HTMLInputElement | HTMLTextAreaElement,
  value: string,
): void {
  const proto =
    element instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
}

export async function switchTab(container: ParentNode, tab: MemorySettingsTab): Promise<void> {
  // The page itself is the overview, so the way there is the Back control of the other two views.
  const btn = container.querySelector<HTMLButtonElement>(
    tab === "overview" ? '[data-settings-subpage-back="memory"]' : `[data-memory-tab="${tab}"]`,
  );
  expect(btn).not.toBeNull();
  await act(async () => {
    btn?.click();
  });
  await waitForCondition(() => {
    expect(container.querySelectorAll("[data-memory-panel]")).toHaveLength(1);
    expect(container.querySelector(`[data-memory-panel="${tab}"]`)).not.toBeNull();
  });
}

type TipTapCanvasEl = HTMLElement & {
  editor?: {
    getJSON: () => Record<string, unknown>;
    commands: { setContent: (html: string, opts?: { emitUpdate?: boolean }) => void };
  };
};

export async function openEditor(container: HTMLElement): Promise<void> {
  await act(async () => {
    findButton(container, "Edit")?.click();
  });
  await waitForCondition(() => {
    expect(container.querySelector<TipTapCanvasEl>("[data-memory-editor-canvas]")?.editor).toBeTruthy();
  });
}

function requireEditorCanvas(container: HTMLElement): TipTapCanvasEl {
  const canvas = container.querySelector<TipTapCanvasEl>("[data-memory-editor-canvas]");
  if (!canvas?.editor) throw new Error("TipTap Live WYSIWYG canvas missing");
  return canvas;
}

export function getEditorMarkdown(container: HTMLElement): string {
  const canvas = requireEditorCanvas(container);
  return tiptapDocToMarkdown(canvas.editor!.getJSON());
}

export function setEditorMarkdown(container: HTMLElement, markdown: string): void {
  const canvas = requireEditorCanvas(container);
  canvas.editor!.commands.setContent(markdownToEditorHtml(markdown), { emitUpdate: true });
}

async function renderV2ConnectedMemoryPage(options?: {
  readonly hasGitDir?: boolean;
  readonly dreamStage?: string | null;
  readonly initialTab?: MemorySettingsTab;
}) {
  const world = demoWorld();
  const fakeHost = new FakeHost(world, {
    runStepMs: 60_000,
    now: () => DEMO_NOW.toISOString(),
  });
  let tick = 0;
  const v2Memory = new FakeMemory("memory", {
    emit: (frame: HostFrame) => {
      for (const cb of frameCbs) cb(frame);
    },
    now: () => {
      tick += 1;
      const sec = String(tick).padStart(2, "0");
      return `2026-12-01T15:00:${sec}Z`;
    },
  });
  if (options?.hasGitDir) v2Memory.setHasGitDirForTest(true);
  if (options?.dreamStage !== undefined) v2Memory.setDreamStageForTest(options.dreamStage);

  const frameCbs = new Set<(frame: HostFrame) => void>();
  const sentCommands: Array<Record<string, unknown>> = [];
  const baseClient = new HostClient(fakeHost, {
    outbox: memoryStorage(),
    cache: null,
    demo: "memory",
  });
  cleanups.push(() => baseClient.close());

  let reqSeq = 0;
  const v2CommandTypes = new Set<string>([
    "memory_list_files",
    "memory_read_file",
    "memory_write_file",
    "memory_search",
    "memory_forget",
    "memory_sync_now",
    "memory_compact",
    "memory_rebuild_index",
    "memory_dream_now",
    "memory_cancel_dream",
    "memory_dream_pending",
    "memory_dream_resolve",
    "memory_turn_receipt",
    "memory_list_history_runs",
    "memory_revert_run",
    "memory_semantic_action",
    "memory_effective_prompt",
    "memory_remove_file",
  ]);

  const origCommand = baseClient.command.bind(baseClient);
  vi.spyOn(baseClient, "command").mockImplementation(async (body: CommandBody) => {
    const raw = body as unknown as Record<string, unknown>;
    sentCommands.push(raw);
    const type = String(raw.type ?? "");
    const reqId = `v2-req-${++reqSeq}`;
    if (v2CommandTypes.has(type)) {
      const reply = v2Memory.handleCommand({
        ...raw,
        reqId,
        clientRequestId: `v2-creq-${reqSeq}`,
      } as unknown as MemoryCommandFrame | MemoryV2CommandFrame);
      return { ...reply, reqId };
    }
    if (type === "update_settings") {
      v2Memory.applySettingsPatch(raw);
      return { type: "command_result", reqId, ok: true, value: {} };
    }
    if (type === "update_bot") {
      if (typeof raw.botId === "string" && typeof raw.excludeSharedMemory === "boolean") {
        v2Memory.setBotExclusionForTest(raw.botId, raw.excludeSharedMemory);
      }
      return { type: "command_result", reqId, ok: true, value: {} };
    }
    return origCommand(body);
  });

  vi.spyOn(baseClient, "watchMemoryStatus").mockImplementation((cb) => {
    const subId = `v2-sub-${++reqSeq}`;
    const listener = (frame: HostFrame) => {
      if (frame.type === "memory_status" && frame.subId === subId) {
        cb({ state: "ready", status: frame.status, message: null });
      }
    };
    frameCbs.add(listener);
    v2Memory.subscribe(subId);
    return () => {
      frameCbs.delete(listener);
      v2Memory.unsubscribe(subId);
    };
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  await act(async () => {
    root.render(
      <HostProvider
        value={{
          client: baseClient,
          rawTransport: fakeHost,
          now: () => DEMO_NOW,
          desktop: false,
          build: null,
        }}
      >
        <MemorySettingsMain
          {...(options?.initialTab ? { initialTab: options.initialTab } : {})}
        />
      </HostProvider>,
    );
  });
  await waitForCondition(() => {
    expect(container.querySelector("[data-memory-tab]")).not.toBeNull();
    if (!options?.initialTab || options.initialTab === "overview") {
      expect(container.textContent).toContain("USER.md");
    }
  });

  return { container, v2Memory, sentCommands };
}

export { renderV2ConnectedMemoryPage };
