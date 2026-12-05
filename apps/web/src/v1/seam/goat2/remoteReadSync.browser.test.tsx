import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import { page } from "vitest/browser";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { V1I18n } from "@v1/surfaces";
import { App } from "../../../App.tsx";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { HostClient } from "../../../host/client.ts";
import { wireFrames } from "../../../host/demoPerfSubagents.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import { threadKey } from "../../../host/threadIdentity.ts";
import { UiStore } from "../../../ui-state/uiState.ts";

it("sends a stored read to the remote owner when its published card turns unread", async () => {
  await page.viewport(1440, 900);
  const world = demoWorld();
  const local = world.threads["t-copy"];
  if (!local) throw new Error("Missing local twin");
  const machine = { nodeId: "q21-read-owner", name: "Studio" };
  const remoteKey = threadKey(local.card.id, machine);
  const remote = { ...local, card: { ...local.card, machine, unread: false } };
  world.threads[remoteKey] = remote;
  const fake = new FakeHost(world);
  const onFrame = fake.onFrame.bind(fake);
  fake.onFrame = listener => onFrame(frame => listener(frame.type === "host_status"
    ? { ...frame, remoteMarkRead: true }
    : frame));
  const client = new HostClient(wireFrames(fake), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const seq = remote.card.appliedSeq;
  const ui = new UiStore({
    mode: "threads", threadId: null, sidebarOpen: true,
    readPositions: { [remoteKey]: { seq, excerpt: "" } },
  }, null);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const reads = () => fake.received.filter(frame => frame.type === "mark_read" && frame.threadId === local.card.id);
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1I18n><App ui={ui} scene={null} /></V1I18n>
    </HostProvider>);
    await vi.waitFor(() => {
      expect(client.getSnapshot().state.cards[remoteKey]?.unread).toBe(false);
      expect(client.remoteMarkRead()).toBe(true);
      expect(container.querySelector("[data-testid=sidebar-row-card]")).not.toBeNull();
    }, { timeout: 10_000 });
    expect(reads()).toHaveLength(0);
    remote.card = { ...remote.card, unread: true };
    fake.setCardContextUsage(remoteKey, { usedTokens: 14 });
    await vi.waitFor(() => expect(reads()).toHaveLength(1));
    expect(reads()[0]).toMatchObject({ threadId: local.card.id, seq, machine });
  } finally {
    root.unmount();
    client.close();
    container.remove();
  }
});
