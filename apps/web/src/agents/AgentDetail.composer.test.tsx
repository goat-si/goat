// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld, withRunningSubagents, AGENTS_SCENE_RUNNING_CHILD } from "../host/demoWorld.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { clearComposerStopStateForTests } from "../threads/usePersistentComposerStop.ts";
import { AgentDetail, type AgentDetailData, type LoadAgentDetail } from "./AgentDetail.tsx";
import { nativeLines } from "./AgentTranscript.tsx";
import type { AgentEntry } from "./model.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}

vi.mock("./AgentTranscript", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./AgentTranscript")>();
  return {
    ...actual,
    AgentTranscript: () => <div data-testid="stub-transcript" />,
  };
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;
let activeClient: HostClient | null = null;

afterEach(() => {
  clearComposerStopStateForTests();
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  activeClient?.close();
  activeClient = null;
  container?.remove();
  container = null;
  vi.restoreAllMocks();
});

function setTextareaValue(el: HTMLTextAreaElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function makeProviderPort(): HostProviderPort {
  const entries = demoProviderEntries("2026-12-01T10:00:00Z");
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: (listener: (state: unknown) => void) => {
      listener({ ready: true, providerHandoff: false });
      return () => {};
    },
  } as unknown as HostProviderPort;
}

function makeNativeEntry(overrides: Partial<AgentEntry> = {}): AgentEntry {
  return {
    key: "native:t-1:codex:sub-1",
    origin: "provider_native",
    parentThreadId: "t-1",
    childThreadId: null,
    itemId: "call:sub-1",
    runId: "run-1",
    driver: "codex",
    subagentId: "sub-1",
    title: "Galileo",
    task: "Inspect crate",
    providerInstanceId: "codex",
    model: "gpt-5.4",
    effort: null,
    lifecycle: "done",
    needsYou: false,
    createdAt: Date.parse("2026-12-01T10:00:00Z"),
    updatedAt: Date.parse("2026-12-01T10:00:10Z"),
    summary: null,
    canOpen: false,
    canStop: false,
    canOpenDetail: true,
    ...overrides,
  };
}

describe("AgentDetail interactive composer (ModelChip + unified Stop/Send)", () => {
  it("renders interactive ModelChip for app_owned child thread and dispatches change_thread_model", async () => {
    const world = withRunningSubagents(demoWorld());
    const childId = AGENTS_SCENE_RUNNING_CHILD;
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    const commandSpy = vi.spyOn(client, "command");

    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({
      kind: "available",
      activity: null,
      finalResponse: null,
    }));

    const agent: AgentEntry = {
      key: `thread:${childId}`,
      origin: "app_owned",
      parentThreadId: "t-coordinator",
      childThreadId: childId,
      viewThreadId: childId,
      itemId: null,
      runId: "run-a2",
      driver: "codex",
      subagentId: null,
      title: "Audit Worker",
      task: "Audit panel",
      providerInstanceId: "codex",
      model: "gpt-6.1-sol",
      effort: null,
      lifecycle: "running",
      needsYou: false,
      createdAt: Date.parse("2026-12-01T10:00:00Z"),
      updatedAt: Date.parse("2026-12-01T10:05:00Z"),
      summary: null,
      canOpen: true,
      canStop: true,
      canOpenDetail: true,
    };
    const { displayName: _name, ...baseProvider } = demoProviderEntries("2026-12-01T10:00:00Z")[0]!;
    const provider = { ...baseProvider, accountName: "a•••@example.com" };

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    await act(async () => {
      root?.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ProvidersProvider port={makeProviderPort()}>
            <AgentDetail
              agent={agent}
              provider={provider}
              visible
              loadDetail={loadDetail}
              onBack={() => {}}
              onOpenThread={() => {}}
              sendMessage={async () => {}}
            />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    // Interactive ModelChip button renders instead of the static dead span
    await vi.waitFor(() => {
      expect(container?.querySelector("[data-model-chip]")).not.toBeNull();
    });
    expect(container?.textContent).toContain("a•••@example.com");
    expect(container.querySelector("[data-agent-composer-model]")).toBeNull();

    // Click ModelChip trigger to open picker and switch child thread model
    const chipButton = container.querySelector<HTMLButtonElement>("button[data-model-chip-trigger]");
    expect(chipButton).not.toBeNull();
    await act(async () => {
      chipButton?.click();
    });

    await vi.waitFor(() => {
      const targetBtn = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)")].find(
        (b) => b.getAttribute("aria-pressed") !== "true",
      );
      expect(targetBtn).toBeDefined();
    });

    const targetBtn = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)")].find(
      (b) => b.getAttribute("aria-pressed") !== "true",
    );
    await act(async () => {
      targetBtn?.click();
    });
    await vi.waitFor(() => {
      expect(commandSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          type: "change_thread",
          threadId: childId,
        }),
      );
    });
  });

  it("shows ONLY Stop when running with empty draft, switches to ONLY Send when draft is typed, and stops child thread on click", async () => {
    const world = withRunningSubagents(demoWorld());
    const childId = AGENTS_SCENE_RUNNING_CHILD;
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    activeClient = client;
    const commandSpy = vi.spyOn(client, "command");

    const loadDetail = vi.fn<LoadAgentDetail>(async () => ({
      kind: "available",
      activity: null,
      finalResponse: null,
    }));

    const agent: AgentEntry = {
      key: `thread:${childId}`,
      origin: "app_owned",
      parentThreadId: "t-coordinator",
      childThreadId: childId,
      viewThreadId: childId,
      itemId: null,
      runId: "run-a2",
      driver: "codex",
      subagentId: null,
      title: "Audit Worker",
      task: "Audit panel",
      providerInstanceId: "codex",
      model: "gpt-6.1-sol",
      effort: null,
      lifecycle: "running",
      needsYou: false,
      createdAt: Date.parse("2026-12-01T10:00:00Z"),
      updatedAt: Date.parse("2026-12-01T10:05:00Z"),
      summary: null,
      canOpen: true,
      canStop: true,
      canOpenDetail: true,
    };

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    await act(async () => {
      root?.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <ProvidersProvider port={makeProviderPort()}>
            <AgentDetail
              agent={agent}
              visible
              loadDetail={loadDetail}
              onBack={() => {}}
              onOpenThread={() => {}}
              sendMessage={async () => {}}
            />
          </ProvidersProvider>
        </HostProvider>,
      );
    });

    // Running + empty draft -> ONLY Stop circle visible, no Send button
    await vi.waitFor(() => {
      expect(container?.querySelector("[data-stop]")).not.toBeNull();
    });
    expect(container.querySelector("[data-send]")).toBeNull();

    // Type a follow-up message -> switches to ONLY Send circle, no Stop button
    const editor = container.querySelector<HTMLTextAreaElement>("textarea");
    if (editor) {
      await act(async () => {
        setTextareaValue(editor, "Focus on dark mode");
      });
      expect(container.querySelector("[data-send]")).not.toBeNull();
      expect(container.querySelector("[data-stop]")).toBeNull();

      // Clear draft -> returns to ONLY Stop circle
      await act(async () => {
        setTextareaValue(editor, "");
      });
    }

    const stopBtn = container.querySelector<HTMLElement>("[data-stop]");
    expect(stopBtn).not.toBeNull();
    await act(async () => {
      stopBtn?.click();
    });
    expect(commandSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "stop_thread",
        threadId: childId,
      }),
    );
  });
});

describe("AgentTranscript nativeLines projection", () => {
  it("suppresses empty input.accepted bubble when prompt is blank", () => {
    const lines = nativeLines(
      makeNativeEntry({ task: "   " }),
      { kind: "available", activity: null, finalResponse: "Done.", task: "" },
    );
    expect(lines.some((l) => l.type === "input.accepted")).toBe(false);
    expect(lines.some((l) => l.type === "run.started")).toBe(true);
    expect(lines.some((l) => l.type === "item.completed" && l.item.type === "assistant_message")).toBe(true);
  });

  it("projects progress activity as a structured timeline work item when subagentActivity.steps is empty", () => {
    const lines = nativeLines(
      makeNativeEntry({ lifecycle: "running", task: "Check tests" }),
      { kind: "available", activity: "Running cargo test -p goat2-engine-codex", finalResponse: null },
    );
    const workItem = lines.find(
      (l) => l.type === "item.completed" && l.item.id === "native-progress" && l.item.type === "dynamic_tool",
    );
    expect(workItem).toBeDefined();
    if (workItem?.type === "item.completed") {
      expect(workItem.item.title).toBe("Running cargo test -p goat2-engine-codex");
      expect(workItem.item.status).toBe("running");
    }
    expect(lines.some((l) => l.type === "run.finished")).toBe(false);
  });

  it("folds adjacent model tool call and matching tool_output into one dynamic_tool item without duplication", () => {
    const data: Extract<AgentDetailData, { kind: "available" }> = {
      kind: "available",
      activity: null,
      finalResponse: "All checks passed.",
      model: "gemini-3-pro",
      durationMs: 12_000,
      subagentActivity: {
        truncated: false,
        steps: [
          { kind: "input", text: "Inspect crate" },
          { kind: "model", model: "gemini-3-pro", tools: ["read_file"] },
          { kind: "tool_output", tools: ["read_file"], text: "Cargo.toml contents" },
          { kind: "model", model: "gemini-3-pro", text: "All checks passed." },
        ],
      },
    };
    const lines = nativeLines(makeNativeEntry({ driver: "antigravity" }), data);
    const toolItems = lines.filter(
      (l) => l.type === "item.completed" && l.item.type === "dynamic_tool",
    );
    expect(toolItems).toHaveLength(1);
    if (toolItems[0]?.type === "item.completed" && isKnownTurnItem(toolItems[0].item) && toolItems[0].item.type === "dynamic_tool") {
      expect(toolItems[0].item.toolName).toBe("read_file");
      expect(toolItems[0].item.output).toBe("Cargo.toml contents");
    }
    const assistantItems = lines.filter(
      (l) => l.type === "item.completed" && l.item.type === "assistant_message",
    );
    expect(assistantItems).toHaveLength(1);
  });

  it("folds parallel tool calls with GENERIC outputs in FIFO order and strips timestamp/raw dumps", () => {
    const data: Extract<AgentDetailData, { kind: "available" }> = {
      kind: "available",
      activity: null,
      finalResponse: "Audit complete.",
      model: "gemini-4-neon",
      durationMs: 4_000,
      subagentActivity: {
        truncated: false,
        steps: [
          { kind: "model", model: "gemini-4-neon", tools: ["read_file", "goat-direct.goat_call"] },
          {
            kind: "tool_output",
            text: "Created At: 2026-12-09T11:48:00Z\nCompleted At: 2026-12-09T11:48:01Z\nShowing lines 1-40 of 200\nconst x = 1;",
          },
          {
            kind: "tool_output",
            text: "Created At: 2026-12-09T11:48:01Z\n{\"ok\":true}",
          },
          { kind: "model", model: "gemini-4-neon", text: "Audit complete." },
        ],
      },
    };
    const lines = nativeLines(makeNativeEntry({ driver: "antigravity" }), data);
    const toolItems = lines.filter(
      (l) => l.type === "item.completed" && l.item.type === "dynamic_tool",
    );
    expect(toolItems).toHaveLength(2);
    if (toolItems[0]?.type === "item.completed" && isKnownTurnItem(toolItems[0].item) && toolItems[0].item.type === "dynamic_tool") {
      expect(toolItems[0].item.toolName).toBe("read_file");
      expect(toolItems[0].item.title).toBe("Read file");
      expect(toolItems[0].item.output).not.toContain("Created At:");
      expect(toolItems[0].item.toolSummary).toBeUndefined();
    }
    if (toolItems[1]?.type === "item.completed" && isKnownTurnItem(toolItems[1].item) && toolItems[1].item.type === "dynamic_tool") {
      expect(toolItems[1].item.toolName).toBe("goat-direct.goat_call");
      expect(toolItems[1].item.title).not.toContain("goat-direct");
      expect(toolItems[1].item.output).toBe('{"ok":true}');
      expect(toolItems[1].item.toolSummary).toBeUndefined();
    }
  });

  it("preserves FIFO tool folding when a model step carries both commentary text and tools, and omits timestamp-only output", () => {
    const data: Extract<AgentDetailData, { kind: "available" }> = {
      kind: "available",
      activity: null,
      finalResponse: "All good.",
      model: "gemini-4-neon",
      durationMs: 3_000,
      subagentActivity: {
        truncated: false,
        steps: [
          { kind: "model", model: "gemini-4-neon", text: "Checking both files.", tools: ["read_file", "run_command"] },
          { kind: "tool_output", text: "Created At: 2026-12-09T11:48:00Z\nCompleted At: 2026-12-09T11:48:01Z\n" },
          { kind: "tool_output", text: "Created At: 2026-12-09T11:48:01Z\nAll tests passed." },
          { kind: "model", model: "gemini-4-neon", text: "All good." },
        ],
      },
    };
    const lines = nativeLines(makeNativeEntry({ driver: "antigravity" }), data);
    const toolItems = lines.filter(
      (l) => l.type === "item.completed" && l.item.type === "dynamic_tool",
    );
    // Exactly 2 folded tool items — zero orphan Tool output rows!
    expect(toolItems).toHaveLength(2);
    if (toolItems[0]?.type === "item.completed" && isKnownTurnItem(toolItems[0].item) && toolItems[0].item.type === "dynamic_tool") {
      expect(toolItems[0].item.toolName).toBe("read_file");
      expect(toolItems[0].item.output).toBeUndefined();
    }
    if (toolItems[1]?.type === "item.completed" && isKnownTurnItem(toolItems[1].item) && toolItems[1].item.type === "dynamic_tool") {
      expect(toolItems[1].item.toolName).toBe("run_command");
      expect(toolItems[1].item.output).toBe("All tests passed.");
    }
  });
});
