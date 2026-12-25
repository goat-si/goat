// @vitest-environment jsdom
// Screens that read a host_status flag while rendering hear the status itself. The demo host sends no launchPages, so its
// status makes the client notify nobody else: each case flips a flag with nothing else changing on the client.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { BotProfile, ThreadCard, TurnCheckpoint } from "@goat2/contracts-rs";
import { useBotChatSelection } from "../bot-home/useBotChatSelection.tsx";
import { useThreadActionMenu } from "../threads/useThreadActionMenu.ts";
import { useCheckpointPlanSupported } from "../state/checkpointPlanRestore.ts";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { useTurnDiffFromHost } from "../timeline/turnDiffFromHost.ts";
import type { TurnDiffSummary } from "../types.ts";
import { ArchivedThreadsMain } from "../settings/ArchivedThreadsPage.tsx";
import type { BotRowData } from "./cardSelectors.ts";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { HostProvider, useClient } from "./HostProvider.tsx";
import { memoryStorage } from "./outbox.ts";
import { threadKey } from "./threadIdentity.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  useCheckpointRollbackStore.getState().resetForTests();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

const LOCAL = "t-flag-local";
const REMOTE = "t-flag-remote";
const MACHINE = { nodeId: "node-b", name: "Studio" };

async function mount(node: ReactNode) {
  const world = demoWorld();
  const base = Object.values(world.threads)[0]!.card;
  const card = (over: Partial<ThreadCard>) => ({ ...base, kind: "user", sideChatOf: undefined, ...over }) as unknown as ThreadCard;
  world.threads[LOCAL] = { card: card({ id: LOCAL, archivedAt: "2026-12-01T00:00:00Z" }), lines: [] };
  world.threads[REMOTE] = { card: card({ id: REMOTE, machine: MACHINE }), lines: [] };
  const fake = new FakeHost(world, { connect: "open" });
  fake.holdHostStatus();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  await vi.waitFor(() => expect(client.getSnapshot().state.cards[LOCAL]).toBeDefined());
  await act(async () => { root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{node}</HostProvider>); });
  // The client wakes its listeners in an animation frame: one asked for after the last start-up frame runs behind that.
  await vi.waitFor(() => expect([client.getSnapshot().connection, client.getSnapshot().state.cardsCaughtUp]).toEqual(["open", true]));
  await act(async () => { await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))); });
  /** Sends the first status; flags the demo host does not advertise are answered by the given getters from then on. */
  const status = async (flip: () => void = () => {}) => { await act(async () => { flip(); fake.releaseHostStatus(); }); };
  return { client, status };
}

it("offers the checkpoint plan restore once the status says the host serves it", async () => {
  function Probe() { return <p>{String(useCheckpointPlanSupported(useClient(), LOCAL))}</p>; }
  const { client, status } = await mount(<Probe />);
  expect(container.textContent).toBe("false");
  await status(() => { vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true); });
  expect(container.textContent).toBe("true");
});

it("reads the host's own reverted marks once the status says it keeps them", async () => {
  const summary = { runId: "r-1", files: [], reverted: true } as unknown as TurnDiffSummary;
  function Probe() { return <p>{String(useTurnDiffFromHost(summary, LOCAL).reverted)}</p>; }
  useCheckpointRollbackStore.setState({
    checkpointsByThread: { [LOCAL]: { loaded: true, error: null, isGitRepo: false, turns: [{ turn: 1, runId: "r-1", status: "ready", reverted: false } as unknown as TurnCheckpoint] } },
  } as unknown as Parameters<typeof useCheckpointRollbackStore.setState>[0]);
  const { client, status } = await mount(<Probe />);
  expect(container.textContent).toBe("true");
  await status(() => { vi.spyOn(client, "checkpointRevertMarkers").mockReturnValue(true); });
  expect(container.textContent).toBe("false");
});

it("shows the bot chat tabs once the status says the host runs them", async () => {
  const bot = demoWorld().bots[0]! as BotProfile;
  const row = { botId: bot.botId, name: bot.name, threadId: bot.sessionThreadId, card: null } as unknown as BotRowData;
  const bots = { [bot.botId]: { ...bot, chatTabs: [] } };
  function Probe() { return <p>{String(Boolean(useBotChatSelection(row, bots).tabs))}</p>; }
  const { status } = await mount(<Probe />);
  expect(container.textContent).toBe("false");
  await status();
  expect(container.textContent).toBe("true");
});

it("enables a remote thread's palette actions once the status says the host forwards them", async () => {
  function Probe() {
    const { readMenu } = useThreadActionMenu({ threadRef: { environmentId: "goat2", threadId: threadKey(REMOTE, MACHINE) }, projectCwd: null } as unknown as Parameters<typeof useThreadActionMenu>[0]);
    const rename = readMenu()?.items.find((item) => item.id === "rename");
    return <p>{rename ? (rename.disabled ? "disabled" : "enabled") : "missing"}</p>;
  }
  const { client, status } = await mount(<Probe />);
  expect(container.textContent).toBe("disabled");
  await status(() => { vi.spyOn(client, "remoteThreadCommands").mockReturnValue(true); });
  expect(container.textContent).toBe("enabled");
});

it("words an archived thread's delete as permanent once the status says so", async () => {
  const { client, status } = await mount(<ArchivedThreadsMain />);
  const button = (label: string) => container.querySelector<HTMLButtonElement>(`[data-archived-thread="${LOCAL}"] button[aria-label^="${label}"]`);
  await act(async () => button("Delete ")!.click());
  expect(button("Confirm delete")!.textContent).toBe("Delete");
  await status(() => { vi.spyOn(client, "softDeleteReceipts").mockReturnValue(false); });
  expect(button("Confirm delete")!.textContent).toBe("Delete permanently");
});
