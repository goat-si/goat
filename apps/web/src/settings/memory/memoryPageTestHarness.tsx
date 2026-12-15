import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { DEMO_NOW, demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { FakeMemory, type MemoryCommandFrame, type MemoryV2CommandFrame } from "../../host/fakeMemory.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { CommandBody, HostFrame } from "../../host/wire.ts";
import { MemorySettingsMain, type MemorySettingsTab } from "../MemorySettingsPage.tsx";

export const cleanups: Array<() => void> = [];

export function openProjects(container: HTMLElement) {
  const toggle = container.querySelector<HTMLButtonElement>('[data-memory-folder-toggle="projects/"]');
  expect(toggle?.getAttribute("aria-expanded")).toBe("false");
  act(() => toggle?.click());
  expect(toggle?.getAttribute("aria-expanded")).toBe("true");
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
    await new Promise((resolve) => setTimeout(resolve, 45));
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });

  return { container, v2Memory, sentCommands };
}

export { renderV2ConnectedMemoryPage };
