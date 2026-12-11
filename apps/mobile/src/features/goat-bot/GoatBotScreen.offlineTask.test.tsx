import "./goatBotScreenTestHarness";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import type { BotProfile } from "@goat2/contracts";
import { act } from "react";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  composer,
  navigation,
  remote,
  render,
  screenSession,
  setupComposer,
  setupTaskNavigation,
  typeInto,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => false,
}));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ botRef: null }),
}));

const card = (target: Extract<GoatBotRow, { kind: "task" }>["card"]["target"]): GoatBotRow => ({
  kind: "task",
  id: "card",
  createdAt: "2026-10-12T09:40:00Z",
  firstInGroup: true,
  groupPosition: "single",
  card: {
    key: "task-1",
    revision: 1,
    updatedAt: "2026-10-12T09:40:00Z",
    title: "Check disks",
    statusLabel: "Done",
    tone: "success",
    sourceLabel: null,
    summary: null,
    attentionLabel: null,
    pullRequests: [],
    target,
  },
});
const scout = {
  botId: "scout",
  name: "Scout",
  role: "member",
  color: null,
  avatar: null,
  environmentId: "env",
  sessionThreadId: "scout-thread",
  state: "active",
} as unknown as BotProfile;
const cardButton = (container: HTMLElement) =>
  [...container.querySelectorAll("button")].find((button) =>
    button.getAttribute("aria-label")?.startsWith("Check disks."),
  );

it.each([
  ["main bot", null],
  ["member bot", scout],
] as const)(
  "%s: online or offline, the chat keeps no work card (Home lists it), and a message typed before going offline stays in the box until it can be sent (#3427)",
  async (_name, member) => {
    setupTaskNavigation();
    setupComposer();
    screenSession.supportsTaskThreads = true;
    screenSession.rows = [card({ kind: "none", label: "Unavailable" })];
    const element = () => <GoatBotScreen visible {...(member ? { member } : {})} />;
    const view = await render(element());
    try {
      expect(cardButton(view.container)).toBeUndefined();
      expect(screenSession.chatTasks.map((task) => task.key)).toEqual(["task-1"]);
      const box = () =>
        view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
      const send = () =>
        view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]');
      await typeInto(view.container, "Check the disks again");
      // The computer drops: the chat still keeps no card, the words stay, and Send holds them.
      Object.assign(screenSession, { homeConnected: false, availability: "home_offline" });
      composer.canSend = false;
      await view.rerender(element());
      expect(cardButton(view.container)).toBeUndefined();
      expect(box()?.value).toBe("Check the disks again");
      expect(send()?.disabled).toBe(true);
      await act(async () => send()?.click());
      expect(screenSession.send).not.toHaveBeenCalled();
      // Back online, the same words go out once.
      Object.assign(screenSession, { homeConnected: true, availability: "ready" });
      composer.canSend = true;
      await view.rerender(element());
      expect(box()?.value).toBe("Check the disks again");
      await act(async () => send()?.click());
      expect(screenSession.send).toHaveBeenCalledTimes(1);
      expect(screenSession.send.mock.calls[0]?.[0]).toBe("Check the disks again");
      expect(navigation.dispatch).not.toHaveBeenCalled();
    } finally {
      await view.unmount();
      screenSession.send.mockClear();
      Object.assign(screenSession, { homeConnected: true, availability: "ready", rows: [] });
    }
  },
);

it("opened offline before Home ever read the work list, the chat keeps the work card so it is not lost from both (S2b P2-2)", async () => {
  setupTaskNavigation();
  screenSession.supportsTaskThreads = true;
  Object.assign(screenSession, { homeConnected: false, homeListsWork: false, availability: "home_offline" });
  screenSession.rows = [card({ kind: "none", label: "Unavailable" })];
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(cardButton(view.container)).toBeDefined();
    // Home gets nothing to list it from, so the chat is its one place.
    expect(screenSession.chatTasks).toEqual([]);
    // Once a list is known (connected, or read before a drop), Home lists it and the chat drops it.
    Object.assign(screenSession, { homeConnected: true, homeListsWork: true, availability: "ready" });
    await view.rerender(<GoatBotScreen visible />);
    expect(cardButton(view.container)).toBeUndefined();
    expect(screenSession.chatTasks.map((task) => task.key)).toEqual(["task-1"]);
  } finally {
    await view.unmount();
    setupTaskNavigation();
    screenSession.availability = "ready";
  }
});

it("hands Home the work list the chat keeps, so both list the same work offline (S2f P2-a)", async () => {
  setupTaskNavigation();
  screenSession.supportsTaskThreads = true;
  const keptWork = { scope: JSON.stringify(["env", null]), list: { rows: [], remoteWork: [] } };
  Object.assign(screenSession, { homeConnected: false, availability: "home_offline", keptWork });
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(screenSession.homeWork).toBe(keptWork);
  } finally {
    await view.unmount();
    Object.assign(screenSession, { availability: "ready", keptWork: null, homeWork: undefined });
    setupTaskNavigation();
  }
});

it("offline, a card without Open task still opens its reachable work thread", async () => {
  setupTaskNavigation();
  remote.connected = ["remote"];
  screenSession.homeConnected = false;
  screenSession.rows = [
    card({ kind: "thread", environmentId: "remote", threadId: "worker", host: "mini" } as never),
  ];
  const onSelectThread = vi.fn();
  const view = await render(<GoatBotScreen visible onSelectThread={onSelectThread} />);
  const button = cardButton(view.container);
  expect(button?.disabled).toBe(false);
  await act(async () => button?.click());
  expect(onSelectThread).toHaveBeenCalledWith({ environmentId: "remote", id: "worker" });
  await view.unmount();
});
it("a home that refused this phone says so in the banner and the empty chat, never offline, and keeps the move (#3550, access)", async () => {
  try {
    for (const availability of ["home_offline", "offline"]) {
      Object.assign(screenSession, {
        availability,
        rows: [],
        homeConnected: false,
        homeLabel: "Mac Studio",
        homeKnown: true,
        refusedBy: "Mac Studio",
        moveTarget: { environmentId: "laptop", label: "Laptop" },
      });
      const view = await render(<GoatBotScreen visible />);
      const text = view.container.textContent ?? "";
      expect(text, availability).toContain("GOAT on Mac Studio did not accept this device");
      expect(text, availability).not.toMatch(/isn.t connected|offline/i);
      expect(text, availability).toContain(
        "Pair this device with Mac Studio again to send messages.",
      );
      expect(text, availability).not.toContain("Ask GOAT Bot for anything");
      if (availability === "home_offline") expect(text).toContain("Move GOAT Bot to Laptop");
      await view.unmount();
    }
  } finally {
    Object.assign(screenSession, {
      availability: "ready",
      rows: [],
      homeConnected: true,
      homeLabel: null,
      homeKnown: false,
      refusedBy: null,
      moveTarget: null,
    });
  }
});

it("guard: a home that is only unreachable keeps the offline banner and says the chat waits for it (#3550)", async () => {
  try {
    Object.assign(screenSession, {
      availability: "home_offline",
      rows: [],
      homeConnected: false,
      homeLabel: "Mac Studio",
      homeKnown: true,
      refusedBy: null,
    });
    const view = await render(<GoatBotScreen visible />);
    const text = view.container.textContent ?? "";
    expect(text).toContain("GOAT Bot runs on Mac Studio, which isn't connected.");
    expect(text).not.toContain("did not accept");
    expect(text).toContain("Messages show here once GOAT Bot's computer is back online.");
    expect(text).not.toContain("Ask GOAT Bot for anything");
    await view.unmount();
  } finally {
    Object.assign(screenSession, {
      availability: "ready",
      rows: [],
      homeConnected: true,
      homeLabel: null,
      homeKnown: false,
    });
  }
});

it("offline on a GOAT 2 host, the banner switches the bot to a connected computer in one tap", async () => {
  screenSession.switchBotComputer.mockClear();
  try {
    Object.assign(screenSession, {
      availability: "offline",
      rows: [],
      homeConnected: false,
      switchTarget: { environmentId: "studio", label: "Mac Studio" },
    });
    const view = await render(<GoatBotScreen visible />);
    const switchButton = [...view.container.querySelectorAll("button")].find(
      (button) => button.textContent === "Switch to Mac Studio",
    );
    expect(switchButton).toBeDefined();
    await act(async () => switchButton?.click());
    expect(screenSession.switchBotComputer).toHaveBeenCalledExactlyOnceWith("studio");
    await view.unmount();

    // A Home-claim move already offered keeps the banner to one action.
    Object.assign(screenSession, {
      availability: "home_offline",
      moveTarget: { environmentId: "laptop", label: "Laptop" },
    });
    const claimView = await render(<GoatBotScreen visible />);
    expect(claimView.container.textContent).toContain("Move GOAT Bot to Laptop");
    expect(claimView.container.textContent).not.toContain("Switch to Mac Studio");
    await claimView.unmount();
  } finally {
    Object.assign(screenSession, {
      availability: "ready",
      homeConnected: true,
      switchTarget: null,
      moveTarget: null,
    });
  }
});
