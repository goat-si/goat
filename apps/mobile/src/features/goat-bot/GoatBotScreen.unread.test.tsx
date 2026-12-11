import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act } from "react";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  a11y,
  bot,
  list,
  render,
  screenSession,
  setupComposer,
  typeInto,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

const motion = vi.hoisted(() => ({ reduced: false }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => motion.reduced,
}));

it("marks what the bot said since the last read, and points up to it until the person catches up", async () => {
  const reply = (id: string, createdAt: string): GoatBotRow => ({
    ...bot,
    id,
    createdAt,
    tone: "reply",
    options: [],
  });
  const opened = [
    reply("read", "2026-11-11T10:00:00Z"),
    reply("new-1", "2026-11-11T10:05:00Z"),
    reply("new-2", "2026-11-11T10:06:00Z"),
  ];
  screenSession.rows = opened;
  const snapshot = {
    key: "env:bot:1",
    readUpTo: "2026-11-11T10:01:00Z",
    newestAtOpen: "2026-11-11T10:06:00Z",
  };
  const ids = () => ((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id);
  const pill = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>(
      '[aria-label="2 new messages, scrolls to the first"]',
    );
  const view = await render(<GoatBotScreen visible readSnapshot={snapshot} />);
  try {
    // A reply that arrives while the person is in the chat is read as it comes.
    screenSession.rows = [...opened, reply("live", "2026-11-11T10:20:00Z")];
    await view.rerender(<GoatBotScreen visible readSnapshot={snapshot} />);
    expect(ids()).toEqual(["read", "unread-divider", "new-1", "new-2", "live"]);
    expect(pill(view.container)).toBeNull();
    const viewable = list.props?.onViewableItemsChanged as (info: {
      viewableItems: { index: number }[];
    }) => void;
    await act(async () => viewable({ viewableItems: [{ index: 3 }, { index: 4 }] }));
    expect(pill(view.container)).not.toBeNull();
    await act(async () => pill(view.container)?.click());
    expect(list.scrollToIndex).toHaveBeenCalledWith(
      expect.objectContaining({ index: 1, viewPosition: 0 }),
    );
    expect(pill(view.container)).toBeNull();
    // VoiceOver follows the jump to the "New" line once the list shows it, and only once.
    expect(a11y.focus).not.toHaveBeenCalled();
    await act(async () => viewable({ viewableItems: [{ index: 1 }, { index: 2 }] }));
    expect(a11y.focus).toHaveBeenCalledTimes(1);
    expect(a11y.focus.mock.calls[0]?.[0]?.getAttribute("aria-label")).toBe("New messages");
    await view.rerender(<GoatBotScreen visible readSnapshot={snapshot} />);
    expect(a11y.focus).toHaveBeenCalledTimes(1);
    await typeInto(view.container, "Thanks");
    await act(async () =>
      view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click(),
    );
    expect(ids()).not.toContain("unread-divider");
    // After sending, a reply that comes while the person is away (Control Center) is new again.
    const away = reply("while-away", "2026-11-11T10:30:00Z");
    screenSession.rows = [...opened, reply("live", "2026-11-11T10:20:00Z"), away];
    const stepped = {
      ...snapshot,
      away: [{ after: "2026-11-11T10:20:00Z", upTo: "2026-11-11T10:30:00Z" }],
    };
    await view.rerender(<GoatBotScreen visible readSnapshot={stepped} />);
    expect(ids()).toEqual(["read", "new-1", "new-2", "live", "unread-divider", "while-away"]);
  } finally {
    await view.unmount();
  }

  // A task's own view keeps no read position.
  screenSession.supportsTaskThreads = true;
  const task = (await import("@goat2/contracts")).ChannelTaskId.make("task-1");
  const taskView = await render(<GoatBotScreen visible taskId={task} readSnapshot={snapshot} />);
  expect(ids()).not.toContain("unread-divider");
  await taskView.unmount();
  screenSession.supportsTaskThreads = false;
  screenSession.rows = [];
});

it("keeps a card marked new when it changes again during the visit", async () => {
  const card = (updatedAt: string): GoatBotRow => ({
    kind: "task",
    id: "card",
    createdAt: "2026-11-11T09:00:00Z",
    firstInGroup: true,
    groupPosition: "single",
    card: {
      key: "task-1",
      revision: 1,
      updatedAt,
      title: "Check disks",
      statusLabel: "Running",
      tone: "active",
      sourceLabel: null,
      summary: null,
      attentionLabel: null,
      pullRequests: [],
      target: { kind: "none", label: "Unavailable" },
    },
  });
  const read = { ...bot, id: "read", createdAt: "2026-11-11T10:00:00Z", tone: "reply" as const };
  const snapshot = {
    key: "env:bot:1",
    readUpTo: "2026-11-11T10:01:00Z",
    newestAtOpen: "2026-11-11T10:05:00Z",
  };
  const ids = () => ((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id);
  screenSession.rows = [read, card("2026-11-11T10:05:00Z")];
  const view = await render(<GoatBotScreen visible readSnapshot={snapshot} />);
  try {
    expect(ids()).toEqual(["read", "unread-divider", "card"]);
    screenSession.rows = [read, card("2026-11-11T10:20:00Z")];
    await view.rerender(<GoatBotScreen visible readSnapshot={snapshot} />);
    expect(ids()).toEqual(["read", "unread-divider", "card"]);
  } finally {
    await view.unmount();
    screenSession.rows = [];
  }
});

it("marks what a member bot said since the person last read its chat", async () => {
  const scout = {
    botId: "scout",
    name: "Scout",
    environmentId: "env",
    sessionThreadId: "scout-thread",
    state: "active",
    avatar: null,
  } as unknown as import("@goat2/contracts").BotProfile;
  const read = { ...bot, id: "read", createdAt: "2026-11-11T10:00:00Z", tone: "reply" as const };
  const fresh = { ...bot, id: "fresh", createdAt: "2026-11-11T10:05:00Z", tone: "reply" as const };
  const snapshot = {
    key: "env:scout-thread:1",
    readUpTo: "2026-11-11T10:01:00Z",
    newestAtOpen: "2026-11-11T10:05:00Z",
  };
  const ids = () => ((list.props?.data ?? []) as GoatBotRow[]).map((row) => row.id);
  screenSession.rows = [read, fresh];
  const view = await render(<GoatBotScreen visible member={scout} readSnapshot={snapshot} />);
  try {
    expect(ids()).toEqual(["read", "unread-divider", "fresh"]);
  } finally {
    await view.unmount();
    screenSession.rows = [];
  }
});

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

it("jumps to the New line without animating the scroll under Reduce Motion", async () => {
  const reply = (id: string, createdAt: string): GoatBotRow => ({
    ...bot,
    id,
    createdAt,
    tone: "reply",
    options: [],
  });
  screenSession.rows = [
    reply("read", "2026-11-11T10:00:00Z"),
    reply("new-1", "2026-11-11T10:05:00Z"),
    reply("new-2", "2026-11-11T10:06:00Z"),
  ];
  const snapshot = {
    key: "env:bot:2",
    readUpTo: "2026-11-11T10:01:00Z",
    newestAtOpen: "2026-11-11T10:06:00Z",
  };
  const pill = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>(
      '[aria-label="2 new messages, scrolls to the first"]',
    );
  for (const reduced of [false, true]) {
    motion.reduced = reduced;
    list.scrollToIndex.mockClear();
    const view = await render(<GoatBotScreen visible readSnapshot={snapshot} />);
    try {
      const viewable = list.props?.onViewableItemsChanged as (info: {
        viewableItems: { index: number }[];
      }) => void;
      await act(async () => viewable({ viewableItems: [{ index: 3 }] }));
      await act(async () => pill(view.container)?.click());
      expect(list.scrollToIndex).toHaveBeenCalledWith(
        expect.objectContaining({ index: 1, animated: !reduced }),
      );
    } finally {
      await view.unmount();
    }
  }
  motion.reduced = false;
  screenSession.rows = [];
});

// Bot messages that come in below while the person reads further up: the chat holds still and a
// pill points down to them (the web's bot chat does the same, botChatUnread.ts).

// The list reports a 600 pt viewport over 2000 pt of content; resting at its end is offset 1400.
const VIEWPORT = 600;
const CONTENT = 2000;
const bubble = (id: string, text = id): GoatBotRow => ({
  ...bot,
  id,
  text,
  tone: "reply",
  options: [],
  createdAt: "2026-12-05T10:00:00Z",
});
const newest = (container: HTMLElement, count: number) =>
  container.querySelector<HTMLButtonElement>(
    `[aria-label="${count} new message${count === 1 ? "" : "s"}, scrolls to the newest"]`,
  );

async function openChat(rows: GoatBotRow[]) {
  setupComposer();
  screenSession.rows = rows;
  screenSession.taskChips = new Map();
  screenSession.send.mockClear();
  list.scrollToEnd.mockClear();
  list.scrollToIndex.mockClear();
  const view = await render(<GoatBotScreen visible />);
  const scrollTo = (offsetY: number) =>
    act(async () =>
      (list.props?.onScroll as (event: unknown) => void)({
        nativeEvent: {
          contentOffset: { y: offsetY },
          contentSize: { height: CONTENT },
          layoutMeasurement: { height: VIEWPORT },
        },
      }),
    );
  const arrive = async (next: GoatBotRow[]) => {
    screenSession.rows = next;
    await view.rerender(<GoatBotScreen visible />);
  };
  return { view, scrollTo, arrive };
}

it("holds still while the person reads further up, and points down to the 2nd and 3rd bubble", async () => {
  const first = bubble("first");
  const chat = await openChat([first]);
  try {
    // The list keeps to its end only within a tenth of its viewport, where the pill never shows.
    expect(list.props?.maintainScrollAtEnd).toBe(true);
    expect(list.props?.maintainScrollAtEndThreshold).toBe(0.1);
    await chat.scrollTo(CONTENT - VIEWPORT - 800);
    await chat.arrive([first, bubble("second", "Wor")]);
    // The reply streams in: its text grows, it is still one new message.
    await chat.arrive([first, bubble("second", "Working on it")]);
    expect(newest(chat.view.container, 1)).not.toBeNull();
    await chat.arrive([first, bubble("second", "Working on it"), bubble("third")]);
    const pill = newest(chat.view.container, 2);
    expect(pill).not.toBeNull();
    // Nothing moved the list while the bubbles came in.
    expect(list.scrollToEnd).not.toHaveBeenCalled();
    expect(list.scrollToIndex).not.toHaveBeenCalled();
    await act(async () => pill?.click());
    expect(list.scrollToEnd).toHaveBeenCalledWith({ animated: true });
    expect(newest(chat.view.container, 2)).toBeNull();
  } finally {
    await chat.view.unmount();
  }
});

it("reads what arrives while the chat shows its end, and clears the pill once the person gets there", async () => {
  const first = bubble("first");
  const chat = await openChat([first]);
  try {
    // Within a tenth of the viewport of the end counts as there.
    await chat.scrollTo(CONTENT - VIEWPORT - 50);
    await chat.arrive([first, bubble("second"), bubble("third")]);
    expect(chat.view.container.querySelector('[aria-label$="scrolls to the newest"]')).toBeNull();
    await chat.scrollTo(200);
    await chat.arrive([first, bubble("second"), bubble("third"), bubble("fourth")]);
    expect(newest(chat.view.container, 1)).not.toBeNull();
    await chat.scrollTo(CONTENT - VIEWPORT);
    expect(newest(chat.view.container, 1)).toBeNull();
  } finally {
    await chat.view.unmount();
  }
});

it("takes the person to the end when they send while reading further up", async () => {
  const first = bubble("first");
  const chat = await openChat([first]);
  try {
    await chat.scrollTo(200);
    await chat.arrive([first, bubble("second")]);
    expect(newest(chat.view.container, 1)).not.toBeNull();
    await typeInto(chat.view.container, "Thanks");
    await act(async () =>
      chat.view.container.querySelector<HTMLButtonElement>('[aria-label="Send message"]')?.click(),
    );
    expect(newest(chat.view.container, 1)).toBeNull();
    await act(() => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
    expect(list.scrollToEnd).toHaveBeenCalledTimes(1);
  } finally {
    await chat.view.unmount();
  }
});
