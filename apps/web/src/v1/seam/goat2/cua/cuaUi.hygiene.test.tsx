// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, useSyncExternalStore, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import {
  CUA_EMERGENCY_STOP_EVENT,
  ThreadComputerUseStrip,
} from "./index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function render(element: ReactElement): Promise<{ container: HTMLDivElement; root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

describe("ThreadComputerUseStrip HostClient integration", () => {
  it("wires HostClient stopComputerUse / resumeComputerUse / computer_use_state and dispatches emergency-stop event on false->true", async () => {
    const fake = new FakeHost(demoWorld(), { runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const events: Array<{ reason: string | null }> = [];
    const onStopEvent = (event: Event) => {
      const detail = (event as CustomEvent<{ reason: string | null }>).detail;
      events.push(detail);
    };
    window.addEventListener(CUA_EMERGENCY_STOP_EVENT, onStopEvent);
    cleanups.push(() => window.removeEventListener(CUA_EMERGENCY_STOP_EVENT, onStopEvent));

    expect(client.getSnapshot().computerUseState).toEqual({
      emergencyStopped: false,
      reason: null,
      stoppedAt: null,
    });

    const stopResult = await client.stopComputerUse("Stopped computer use (Esc)");
    expect(stopResult.ok).toBe(true);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    expect(client.getSnapshot().computerUseState?.emergencyStopped).toBe(true);
    expect(client.getSnapshot().computerUseState?.reason).toBe("Stopped computer use (Esc)");
    expect(events).toEqual([{ reason: "Stopped computer use (Esc)" }]);

    // Re-emitting emergencyStopped: true does not re-fire the transition event.
    fake.emitComputerUseState({ emergencyStopped: true, reason: "Still stopped" });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(events).toHaveLength(1);

    // Explicit resume clears emergencyStopped.
    const resumeResult = await client.resumeComputerUse();
    expect(resumeResult.ok).toBe(true);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(client.getSnapshot().computerUseState?.emergencyStopped).toBe(false);
  });

  it("keeps ThreadComputerUseStrip mounted and Esc emergency stop armed while browser cursor frames interleave with OS desktop CUA", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const threadId = Object.keys(client.getSnapshot().state.cards)[0]!;
    const unwatch = client.watchThread(threadId);
    cleanups.push(unwatch);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const onStop = vi.fn();
    const onResume = vi.fn();

    function LiveCursorStripHarness() {
      const desktopCursor = useSyncExternalStore(
        (listener) => client.subscribeThreadAgentCursor(threadId, listener),
        () => client.getThreadDesktopAgentCursor(threadId),
        () => null,
      );
      return (
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursor={desktopCursor}
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          locale="en"
        />
      );
    }

    const { container } = await render(<LiveCursorStripHarness />);
    expect(container.innerHTML).toBe("");

    const pushCursor = (targetId: string, phase: "moving" | "acting" | "hidden", sequence: number) => {
      fake.emitAgentCursor(threadId, {
        identity: {
          environmentId: "local",
          runId: "run-1",
          turnId: "turn-1",
          targetId,
          generation: 1,
          sequence,
        },
        phase,
        point: { fx: 0.4, fy: 0.6 },
        label: "Scout",
      });
    };

    // Desktop CUA starts acting on Notes -> strip mounts and Esc is armed.
    await act(async () => {
      pushCursor("desktop:Notes", "acting", 1);
    });
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();

    // Browser cursor (including 4-tuple runtimeTabId) animates and then hides on the same thread -> desktop strip MUST stay mounted!
    const runtimeTabId = JSON.stringify(["goat2-local", threadId, null, "12345678-1234-1234-1234-123456789abc"]);
    await act(async () => {
      pushCursor(runtimeTabId, "moving", 2);
      pushCursor("tab:1", "acting", 3);
      pushCursor(runtimeTabId, "hidden", 4);
      pushCursor("tab:1", "hidden", 5);
    });
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();
    expect(client.getThreadDesktopAgentCursor(threadId)?.identity.targetId).toBe("desktop:Notes");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-esc-hint=""]')!.click();
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith("Stopped computer use (Esc)");

    // Another active browser tab (4-tuple runtimeTabId) stays alive when desktop:Notes hides -> strip cleanly unmounts.
    onStop.mockClear();
    await act(async () => {
      pushCursor(runtimeTabId, "moving", 6);
      pushCursor("desktop:Notes", "hidden", 7);
    });
    expect(container.innerHTML).toBe("");
    expect(client.getThreadAgentCursor(threadId, runtimeTabId)?.phase).toBe("moving");
  });
});

describe("CUA UI design hygiene and theme token guards", () => {
  it("uses CSS theme tokens with zero un-tokenized light hexes, zero Unicode stop glyphs, zero em-dashes in copy, and zero native title attributes", () => {
    const forbiddenNeutralLightHex =
      /#(?:ffffff|fafafa|f7f7f7|f3f3f3|f2f2f3|f0f0f0|ededed|ececec|e8e8e8|e2e2e2|dfdfdf|dadada|d9d9d9|bdbdbd|8f8f8f|5d5d5d|0d0d0d)\b/gi;
    const cuaFiles = [
      "cuaCopy.ts",
      "cuaIcons.tsx",
      "ComputerUseStatusPill.tsx",
      "ComputerUseEscStopNotice.tsx",
      "ComputerUseApprovalDock.tsx",
      "ThreadComputerUseStrip.tsx",
    ];
    for (const file of cuaFiles) {
      const fullPath = path.resolve(import.meta.dirname, file);
      const raw = fs.readFileSync(fullPath, "utf8");
      const cleaned = raw
        .split("\n")
        .filter((line) => {
          const trimmed = line.trim();
          return !trimmed.startsWith("//") && !trimmed.startsWith("*") && !trimmed.startsWith("/*");
        })
        .join("\n")
        .replace(/var\(--goat2-[^)]+\)/g, "");
      expect(cleaned.match(forbiddenNeutralLightHex), `${file} has raw light hex`).toBeNull();
      expect(raw, `${file} must not use raw Unicode stop glyphs`).not.toMatch(/[⏹🛑■]/u);
      expect(raw, `${file} must not use native HTML title attributes`).not.toMatch(/\btitle=/);
    }

    const copyRaw = fs.readFileSync(path.resolve(import.meta.dirname, "cuaCopy.ts"), "utf8");
    expect(copyRaw).not.toContain("—");
  });
});
