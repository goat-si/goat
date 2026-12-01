// G34 (P3-T): the thread drawer's height cap reserves the real header and composer, as v1 ChatView passes
// composerReservedHeight (ChatView.tsx:2341-2353, :4104) and the drawer reads [data-chat-header] inside [data-chat-column]
// (ThreadTerminalDrawer.tsx:1590-1610, terminalDrawerLayout.ts:36-44). Real drawer, demo host, Chromium.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { useTerminalUiStateStore } from "../../../terminalUiStateStore";
import { toggleThreadTerminalDrawer, V1ThreadTerminal } from "../V1ThreadTerminal";
import { threadRefOf } from "./projectScriptRun";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useTerminalUiStateStore.getState().removeTerminalUiState(threadRefOf("t-copy"));
});

function Column({ threadId, cwd }: { threadId: string; cwd: string }) {
  const [composerArea, setComposerArea] = useState<HTMLDivElement | null>(null);
  return (
    <div data-chat-column="" style={{ display: "flex", flexDirection: "column", height: 400, width: 900 }}>
      <div data-chat-header="" style={{ flexShrink: 0, height: 40 }} />
      <div style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
        <div style={{ flex: 1, minHeight: 0 }} />
        <div ref={setComposerArea} data-composer-area="" style={{ flexShrink: 0, height: 150 }} />
      </div>
      <V1ThreadTerminal threadId={threadId} cwd={cwd} composerArea={composerArea} />
    </div>
  );
}

it("caps the drawer at the column minus the measured header and composer, and follows both as they resize", async () => {
  const world = demoWorld();
  const fake = new FakeHost(world, { connect: "open", now: () => "2026-11-28T15:41:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null });
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => { root.unmount(); box.remove(); });
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <Column threadId="t-copy" cwd={world.threads["t-copy"]!.card.engine.cwd} />
    </HostProvider>,
  );
  // A stored height far above any cap, so the drawer shows its cap.
  useTerminalUiStateStore.getState().setTerminalHeight(threadRefOf("t-copy"), 5000);
  toggleThreadTerminalDrawer("t-copy");
  const drawerHeight = () => document.querySelector("[data-thread-terminal-drawer]")?.getBoundingClientRect().height ?? -1;
  // The window cap (75% of the viewport) stays above the column's budget in this test.
  expect(Math.floor(window.innerHeight * 0.75)).toBeGreaterThan(210);
  await expect.poll(drawerHeight).toBe(400 - 40 - 150);

  box.querySelector<HTMLElement>("[data-composer-area]")!.style.height = "100px";
  await expect.poll(drawerHeight).toBe(400 - 40 - 100);
  box.querySelector<HTMLElement>("[data-chat-header]")!.style.height = "80px";
  await expect.poll(drawerHeight).toBe(400 - 80 - 100);
});
