import "./goatBotScreenTestHarness";
import { act } from "react";
import {
  goatBotActivity,
  type GoatBotActivity,
  type GoatBotRow,
} from "@goat2/client-runtime/goatBot";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import {
  a11y,
  appearance,
  bot,
  layouts,
  list,
  models,
  picker,
  props,
  render,
  screenSession,
  typeInto,
  type LayoutHandler,
} from "./goatBotScreenTestHarness";
import { GoatBotScreen, GoatBotTimelineRow } from "./GoatBotScreen";
import { clearPoolBrainStatus, setPoolBrainStatus } from "@goat2/client/pool-brain";
import { FleetInterestSession } from "@goat2/client/fleet-interest";
import { isComposerAttachmentFileRetained } from "../../lib/composerAttachmentFiles";

it("draws no Pool failover notice when the host has no Pool status", async () => {
  screenSession.environmentId = "pool-off-test";
  const view = await render(<GoatBotScreen visible />);
  try { expect(view.container.querySelector('[aria-label="Dismiss this notice"]')).toBeNull(); }
  finally { await view.unmount(); screenSession.environmentId = null; }
});

it("shows a failover in the main bot chat and not a member chat", async () => {
  const owner = {};
  screenSession.environmentId = "pool-test";
  const fleet = new FleetInterestSession("pool-test", "studio", { openMachine: () => {}, setMachineInterest: () => {} });
  fleet.update([{ status: { machine: { nodeId: "studio", name: "Studio" }, state: "offline" } }, { status: { machine: { nodeId: "laptop", name: "Laptop" }, state: "online" } }]);
  setPoolBrainStatus("pool-test", owner, { machine: "studio", primary: "studio", answering: "laptop", failover: { id: "lease-1", sleepingMachine: "studio", answeredBy: "laptop" } });
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(view.container.textContent).toContain("Studio is asleep or offline. Laptop answers for the main bot meanwhile.");
    const member = { botId: "member", name: "Member", environmentId: "pool-test", sessionThreadId: "thread", state: "active", avatar: null } as never;
    await view.rerender(<GoatBotScreen visible member={member} />);
    expect(view.container.textContent).not.toContain("answers for the main bot meanwhile");
  } finally {
    await view.unmount();
    fleet.close();
    clearPoolBrainStatus("pool-test", owner);
    screenSession.environmentId = null;
  }
});

it("dismisses only this failover and shows a later waiting notice", async () => {
  const owner = {};
  screenSession.environmentId = "pool-dismiss-test";
  const status = (id: string, answeredBy?: string) => ({ machine: "studio", failover: { id, sleepingMachine: "studio", ...(answeredBy ? { answeredBy } : {}) } });
  setPoolBrainStatus("pool-dismiss-test", owner, status("first", "laptop"));
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(view.container.textContent).toContain("laptop answers for the main bot meanwhile");
    await act(async () => view.container.querySelector<HTMLButtonElement>('[aria-label="Dismiss this notice"]')?.click());
    expect(view.container.textContent).not.toContain("laptop answers for the main bot meanwhile");
    await act(async () => setPoolBrainStatus("pool-dismiss-test", owner, status("second")));
    expect(view.container.textContent).toContain("no computer that can answer for the main bot is online");
  } finally {
    await view.unmount();
    clearPoolBrainStatus("pool-dismiss-test", owner);
    screenSession.environmentId = null;
  }
});
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => false,
}));
vi.mock("../../state/entities", () => ({ useThreadShell: () => screenSession.faceShell }));
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ botRef: null }),
}));

it("shows the bot's waiting state in the Home hero", async () => {
  screenSession.activity = {
    state: "working",
    text: "Waiting for you",
    attention: "waiting",
    wait: "you",
  };
  screenSession.faceShell = {
    source: { pendingRuntimeRequest: { kind: "approval", blocking: true } },
  };
  const view = await render(<GoatBotScreen visible />);
  expect(
    view.container.querySelector('[aria-label="Task header"] [data-avatar="waiting"]'),
  ).not.toBeNull();
  await view.unmount();
  screenSession.activity = null;
  screenSession.faceShell = null;
});

it("shows a member's initial and accent in the Home hero", async () => {
  const scout = {
    botId: "scout",
    name: "Scout",
    role: "member",
    color: "#2F6FED",
    avatar: null,
    environmentId: "env",
    sessionThreadId: "scout-thread",
    state: "active",
  } as unknown as import("@goat2/contracts").BotProfile;
  const view = await render(<GoatBotScreen visible member={scout} />);
  const hero = view.container.querySelector('[aria-label="Task header"] [data-avatar]');
  expect(hero?.getAttribute("data-avatar-emoji")).toBe("S");
  expect(hero?.getAttribute("data-avatar-accent")).toBe("#2F6FED");
  await view.unmount();
});

it("releases a picker result that arrives after the GOAT Bot screen unmounts", async () => {
  picker.release.mockClear();
  picker.onPicked = null;
  const file = {
    id: "late-pick",
    type: "file" as const,
    name: "report.pdf",
    mimeType: "application/pdf",
    sizeBytes: 4,
    fileUri: "file:///documents/late-pick.pdf",
  };
  const picked = Promise.withResolvers<ReadonlyArray<typeof file>>();
  const view = await render(<GoatBotScreen visible />);
  const onPicked = picker.onPicked;
  if (!onPicked) throw new Error("expected attachment picker");
  const completion = picked.promise.then(onPicked);
  await view.unmount();
  await act(async () => {
    picked.resolve([file]);
    await completion;
  });
  expect(isComposerAttachmentFileRetained(file.fileUri)).toBe(false);
  expect(picker.release).toHaveBeenCalledWith([file]);
});

it("marks a failed answer as danger and prefixes its accessibility label", async () => {
  const view = await render(<GoatBotTimelineRow {...props} row={bot} />);
  const { container } = view;
  const failure = container.querySelector('[aria-label="Failed: Could not continue"]');
  expect(failure?.getAttribute("data-class")).toContain("text-danger-foreground");
  expect(JSON.parse(failure?.getAttribute("data-style") ?? "null")).toEqual({
    fontSize: 16,
    lineHeight: 23,
  });
  await view.unmount();
});

it("keeps answer chips and the send button off the retired blue message palette", async () => {
  appearance.mode = "dark";
  const rowView = await render(<GoatBotTimelineRow {...props} row={{ ...bot, tone: "reply" }} />);
  const chip = rowView.container.querySelector('[aria-label="A. Try again"]');
  expect(chip?.tagName).toBe("BUTTON");
  expect(rowView.container.innerHTML).not.toMatch(/#2B66C6|#1466D0/i);
  await rowView.unmount();

  const screenView = await render(<GoatBotScreen visible />);
  await typeInto(screenView.container, "Hello");
  const send = screenView.container.querySelector('[aria-label="Send message"]');
  // The coding composer's Send: a 44-point target around a round button in the neutral send ink.
  expect(send?.getAttribute("data-class")).toContain("size-[44px]");
  const circle = send?.querySelector("div");
  expect(JSON.parse(circle?.getAttribute("data-style") ?? "null")).toMatchObject({
    width: 30,
    height: 30,
  });
  expect(circle?.getAttribute("data-class")).toContain("rounded-full");
  expect(circle?.getAttribute("data-class")).toContain("bg-composer-send");
  expect(screenView.container.innerHTML).not.toMatch(/#2B66C6|#1466D0/i);
  await screenView.unmount();
});

it("quotes the message a reply answers inside a full neutral outline, never a one-sided bar (FE-SIDE-ACCENT-01)", async () => {
  const view = await render(
    <GoatBotTimelineRow
      {...props}
      row={{ ...bot, tone: "reply", options: [], replyTo: "Check the disks" }}
    />,
  );
  try {
    const quote = view.container.querySelector('[aria-label="In reply to: Check the disks"]');
    const classes = (quote?.getAttribute("data-class") ?? "").split(/\s+/);
    expect(classes).toContain("border");
    expect(classes).toContain("border-border");
    expect(classes.filter((name) => /^border-[lrtbse](-|$)/.test(name))).toEqual([]);
    expect(quote?.textContent).toContain("Check the disks");
  } finally {
    await view.unmount();
  }
});

it("keeps Send in place, as a coding thread does, and enables it only once there is something to send", async () => {
  const view = await render(<GoatBotScreen visible />);
  const send = () =>
    view.container.querySelector<HTMLButtonElement>('button[aria-label="Send message"]');
  expect(send()?.disabled).toBe(true);
  await typeInto(view.container, "Hello");
  expect(send()?.disabled).toBe(false);
  await typeInto(view.container, "   ");
  expect(send()?.disabled).toBe(true);
  await view.unmount();
});

it("disables the model control when the bot's model cannot change", async () => {
  const select = vi.fn();
  models.main = {
    label: "gpt-6-luna",
    accessibilityLabel: "GOAT Bot model: gpt-6-luna",
    items: [],
    disabled: true,
    select,
  };
  const main = await render(<GoatBotScreen visible />);
  const pill = () => main.container.querySelector('[aria-label="GOAT Bot model: gpt-6-luna"]');
  // On a 1-line row, the model control stays compact icon-only (zero text flash) while keeping its accessible name.
  expect(pill()).not.toBeNull();
  expect(pill()?.textContent).toBe("");
  // A main model that cannot change does not open a menu.
  expect(pill()?.hasAttribute("disabled")).toBe(true);
  expect(pill()?.closest('[data-box="model-menu"]')).toBeNull();
  await main.unmount();

  models.member = {
    label: "claude-opus",
    accessibilityLabel: "Scout model: claude-opus",
    title: "You can't change Scout's model",
    canChange: false,
    items: [],
    select,
  };
  const scout = {
    botId: "scout",
    name: "Scout",
    environmentId: "env",
    sessionThreadId: "scout-thread",
    state: "active",
    avatar: null,
  } as unknown as import("@goat2/contracts").BotProfile;
  const member = await render(<GoatBotScreen visible member={scout} />);
  const memberPill = member.container.querySelector('[aria-label="Scout model: claude-opus"]');
  expect(memberPill).not.toBeNull();
  expect(memberPill?.textContent).toBe("");
  expect(memberPill?.hasAttribute("disabled")).toBe(true);
  expect(memberPill?.closest('[data-box="model-menu"]')).toBeNull();
  await member.unmount();
  models.main = null;
  models.member = null;
});

it("opens the bot's home from the header chip, which a task's own screen does not have", async () => {
  const chat = await render(<GoatBotScreen visible />);
  const chip = chat.container.querySelector<HTMLButtonElement>('[aria-label="Chip GOAT Bot"]');
  expect(screenSession.homeOpen).toBe(false);
  await act(async () => chip?.click());
  expect(screenSession.homeOpen).toBe(true);
  await chat.unmount();

  screenSession.supportsTaskThreads = true;
  const task = (await import("@goat2/contracts")).ChannelTaskId.make("task-1");
  const taskView = await render(<GoatBotScreen visible taskId={task} />);
  expect(taskView.container.querySelector('[aria-label="Chip GOAT Bot"]')).toBeNull();
  await taskView.unmount();
  screenSession.supportsTaskThreads = false;
});

it("tells VoiceOver once per wait on the person or a usage limit, however the wait is reworded, and never for other work", async () => {
  a11y.announce.mockClear();
  screenSession.activity = { state: "working", text: "Copying files" };
  const view = await render(<GoatBotScreen visible />);
  const liveLabel = () => view.container.querySelector("[data-live]")?.getAttribute("aria-label");
  const show = async (activity: GoatBotActivity) => {
    screenSession.activity = activity;
    await view.rerender(<GoatBotScreen visible />);
  };
  try {
    // The same wait, reworded as more is known while it streams: heard once, and TalkBack's live
    // label does not change.
    await show({ state: "working", text: "Waiting for you", attention: "waiting", wait: "you" });
    const firstLabel = liveLabel();
    await show({
      state: "working",
      text: "Waiting for your answer",
      attention: "waiting",
      wait: "you",
    });
    await show({
      state: "working",
      text: "Waiting for your answer on the cache",
      attention: "waiting",
      wait: "you",
    });
    expect(liveLabel()).toBe(firstLabel);
    expect(firstLabel).toBe("GOAT Bot is waiting for you");
    await show({
      state: "working",
      text: "Paused on a usage limit",
      attention: "paused",
      wait: "usage_limit",
    });
    expect(a11y.announce.mock.calls.map((call) => call[0])).toEqual([
      "GOAT Bot is waiting for you",
      "GOAT Bot is paused on a usage limit",
    ]);
    // Waiting on other work reads as working; so does a task update that only sounds like a wait.
    a11y.announce.mockClear();
    await show({ state: "working", text: "Waiting on other work", wait: "other_work" });
    expect(liveLabel()).toBe("GOAT Bot is working");
    expect(view.container.querySelector("[data-face]")?.getAttribute("data-face")).toMatch(
      /^working:/,
    );
    for (const text of ["Waiting for your answer", "Waiting… the build is green"])
      await show({ state: "working", text });
    expect(a11y.announce).not.toHaveBeenCalled();
    expect(liveLabel()).toBe("GOAT Bot is working");
  } finally {
    screenSession.activity = null;
    await view.unmount();
  }
});

it("draws the box on the coding composer's glass surface, with no fill or border of its own", async () => {
  appearance.mode = "light";
  const view = await render(<GoatBotScreen visible />);
  const box = view.container.querySelector('[aria-label="Message GOAT Bot"]');
  const surface = view.container.querySelector('[data-testid="goat-bot-composer-surface"]');
  expect(surface?.contains(box)).toBe(true);
  expect(JSON.parse(surface?.getAttribute("data-style") ?? "null")).toMatchObject({
    borderRadius: 27,
  });
  const style = JSON.parse(box?.getAttribute("data-style") ?? "null");
  expect(style.backgroundColor).toBeUndefined();
  expect(style.borderWidth).toBeUndefined();
  expect(style.fontSize).toBeGreaterThan(0);
  await view.unmount();
  appearance.mode = "dark";
});

it("scales timeline message text when the base font size changes", async () => {
  appearance.baseFontSize = 20;
  const view = await render(<GoatBotTimelineRow {...props} row={{ ...bot, tone: "reply" }} />);
  const message = Array.from(view.container.querySelectorAll("span")).find(
    (element) => element.textContent === bot.text,
  );
  expect(JSON.parse(message?.getAttribute("data-style") ?? "null")).toMatchObject({
    fontSize: 20,
    lineHeight: 29,
  });
  await view.unmount();
  appearance.baseFontSize = 16;
});

it("shows the shared reader's reading and working text below the conversation", async () => {
  screenSession.activity = goatBotActivity({ reading: true, task: null, worker: null });
  const reading = await render(<GoatBotScreen visible />);
  expect(reading.container.textContent).toContain("Reading your message");
  await reading.unmount();

  screenSession.activity = { state: "working", text: "Run df -h" };
  const working = await render(<GoatBotScreen visible />);
  expect(working.container.textContent).toContain("Run df -h");
  expect(working.container.textContent).not.toContain("Reading your message");
  await working.unmount();

  screenSession.activity = null;
  const idle = await render(<GoatBotScreen visible />);
  expect(idle.container.textContent).not.toContain("Run df -h");
  await idle.unmount();
});

it("moves the progress line only while at least half of it shows, whatever moved the list", async () => {
  screenSession.activity = { state: "working", text: "Run df -h" };
  const view = await render(<GoatBotScreen visible />);
  try {
    const sweep = () => view.container.querySelector("[data-sweep]")?.getAttribute("data-sweep");
    const face = () => view.container.querySelector("[data-face]")?.getAttribute("data-face");
    const on = list.props as unknown as {
      onLayout: LayoutHandler;
      onContentSizeChange: (width: number, height: number) => void;
      onScroll: (event: {
        nativeEvent: {
          contentOffset: { y: number };
          contentSize: { height: number };
          layoutMeasurement: { height: number };
        };
      }) => void;
    };
    const scrollTo = (y: number, height = 2000) =>
      act(async () =>
        on.onScroll({
          nativeEvent: {
            contentOffset: { y },
            contentSize: { height },
            layoutMeasurement: { height: 600 },
          },
        }),
      );
    // Nothing moves before the line and the list are measured.
    expect(sweep()).toBe("false");
    expect(face()).toBe("working:false");
    await act(async () => on.onLayout({ nativeEvent: { layout: { height: 600 } } }));
    await act(async () => on.onContentSizeChange(393, 2000));
    await act(async () =>
      layouts.get("goat-bot-progress-line")?.({ nativeEvent: { layout: { height: 40 } } }),
    );
    await scrollTo(1400);
    expect(sweep()).toBe("true");
    expect(face()).toBe("working:true");
    // Scrolled up a screen.
    await scrollTo(800);
    expect(sweep()).toBe("false");
    expect(face()).toBe("working:false");
    await scrollTo(1400);
    expect(sweep()).toBe("true");
    // A new message grows the content below a resting position.
    await act(async () => on.onContentSizeChange(393, 2300));
    expect(sweep()).toBe("false");
    await scrollTo(1700, 2300);
    expect(sweep()).toBe("true");
    // The keyboard shrinks the viewport so the line falls below it.
    await act(async () => on.onLayout({ nativeEvent: { layout: { height: 300 } } }));
    expect(sweep()).toBe("false");
  } finally {
    screenSession.activity = null;
    await view.unmount();
  }
});

it("announces only whether the bot works, reads or waits, not every step it takes", async () => {
  const live = async (activity: GoatBotActivity) => {
    screenSession.activity = activity;
    const view = await render(<GoatBotScreen visible />);
    const region = view.container.querySelector("[data-live]");
    const result = {
      label: region?.getAttribute("aria-label"),
      holdsStep: region?.textContent?.includes(activity.text) ?? false,
      showsStep: view.container.textContent?.includes(activity.text) ?? false,
    };
    await view.unmount();
    return result;
  };
  try {
    const first = await live({ state: "working", text: "Copying files" });
    const second = await live({ state: "working", text: "Run df -h" });
    expect(first).toEqual({ label: "GOAT Bot is working", holdsStep: false, showsStep: true });
    expect(second.label).toBe(first.label);
    expect((await live({ state: "reading", text: "Reading" })).label).toBe("GOAT Bot is reading");
    // A wait is said by what it waits on, so moving from one kind of wait to another is heard.
    expect(
      (await live({ state: "working", text: "Waiting for your answer", wait: "you" })).label,
    ).toBe("GOAT Bot is waiting for you");
    expect(
      (await live({ state: "working", text: "Paused on a usage limit", wait: "usage_limit" }))
        .label,
    ).toBe("GOAT Bot is paused on a usage limit");
    expect(
      (await live({ state: "working", text: "Waiting on other work", wait: "other_work" })).label,
    ).toBe("GOAT Bot is working");
  } finally {
    screenSession.activity = null;
  }
});

it("keeps the progress line in the label text role at larger text sizes", async () => {
  screenSession.activity = { state: "working", text: "Run df -h" };
  const styleAt = async (baseFontSize: number) => {
    appearance.baseFontSize = baseFontSize;
    const view = await render(<GoatBotScreen visible />);
    const style = JSON.parse(
      view.container.querySelector("[data-sweep]")?.getAttribute("data-style") ?? "null",
    ) as { fontSize?: number } | null;
    await view.unmount();
    return style?.fontSize;
  };
  try {
    const regular = await styleAt(16);
    const large = await styleAt(20);
    expect(regular).toBeGreaterThan(0);
    expect(large).toBeGreaterThan(regular ?? 0);
  } finally {
    appearance.baseFontSize = 16;
    screenSession.activity = null;
  }
});

it("opens the conversation at its newest message and keeps following it", async () => {
  const view = await render(<GoatBotScreen visible />);
  // Without initialScrollAtEnd a long conversation opened at its oldest message.
  expect(list.props).toMatchObject({
    initialScrollAtEnd: true,
    maintainScrollAtEnd: true,
    alignItemsAtEnd: true,
  });
  await view.unmount();
});

it("ignores an unsupported task screen and uses main-chat filtering", async () => {
  screenSession.supportsTaskThreads = false;
  const task = (await import("@goat2/contracts")).ChannelTaskId.make("task-1");
  const view = await render(<GoatBotScreen visible taskId={task} />);
  expect(screenSession.workTaskId).toBeUndefined();
  await view.unmount();
  const main = await render(<GoatBotScreen visible />);
  expect(screenSession.requestedTaskId).toBeNull();
  await main.unmount();
});

it("renders legacy task cards without task navigation when the capability is absent", async () => {
  screenSession.supportsTaskThreads = false;
  screenSession.rows = [
    {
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
        statusLabel: "Running",
        tone: "active",
        sourceLabel: null,
        summary: null,
        attentionLabel: null,
        pullRequests: [],
        target: { kind: "none", label: "Unavailable" },
      },
    },
  ];
  const view = await render(<GoatBotScreen visible />);
  expect(view.container.textContent).toContain("Check disks");
  expect(view.container.textContent).toContain("Running");
  expect(view.container.textContent).not.toContain("Task thread ·");
  await view.unmount();
  screenSession.rows = [];
});

it("keeps the main chat a conversation: a work card leaves it for Home's list, which still has it (D3)", async () => {
  screenSession.supportsTaskThreads = true;
  const reply = (id: string, groupPosition: "first" | "last"): GoatBotRow => ({
    ...bot,
    id,
    tone: "reply",
    options: [],
    firstInGroup: groupPosition === "first",
    groupPosition,
  });
  screenSession.rows = [
    reply("ack", "first"),
    {
      kind: "task",
      id: "card",
      createdAt: "2026-10-12T09:40:00Z",
      firstInGroup: false,
      groupPosition: "last",
      card: {
        key: "task-1",
        revision: 1,
        updatedAt: "2026-10-12T09:40:00Z",
        title: "Check disks",
        statusLabel: "Running",
        tone: "active",
        sourceLabel: null,
        summary: null,
        attentionLabel: null,
        pullRequests: [],
        target: { kind: "none", label: "Unavailable" },
      },
    },
  ];
  const view = await render(<GoatBotScreen visible />);
  try {
    // The chat holds messages and decisions, as on the web; the work it started is on Home.
    expect(view.container.textContent).not.toContain("Check disks");
    const rows = (list.props?.data ?? []) as GoatBotRow[];
    expect(rows.map((row) => row.id)).toEqual(["ack"]);
    // The reply left alone closes its own group, so no gap waits for a card that is not there.
    expect(rows[0]?.kind === "bot" ? rows[0].groupPosition : null).toBe("single");
    expect(screenSession.chatTasks.map((card) => card.key)).toEqual(["task-1"]);
  } finally {
    await view.unmount();
    screenSession.rows = [];
    screenSession.supportsTaskThreads = false;
  }
});

it("shows a task chip in the task header only when one exists, without the status it states", async () => {
  const task = (await import("@goat2/contracts")).ChannelTaskId.make("task-1");
  screenSession.supportsTaskThreads = true;
  screenSession.rows = [
    {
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
        statusLabel: "Running",
        tone: "active",
        sourceLabel: null,
        summary: "Disk summary",
        attentionLabel: null,
        pullRequests: [],
        target: { kind: "none", label: "Unavailable" },
      },
    },
  ];
  const view = await render(<GoatBotScreen visible taskId={task} />);
  expect(view.container.querySelector('[aria-label="Task header"]')?.textContent).toContain(
    "Disk summary",
  );
  // The task's status comes from the current list; the chat card's own may be stale.
  expect(view.container.querySelector('[aria-label="Task header"]')?.textContent).not.toContain(
    "Running",
  );
  expect(list.props?.data).toEqual([]);
  await view.unmount();
  screenSession.rows = [];
  const empty = await render(<GoatBotScreen visible taskId={task} />);
  expect(empty.container.querySelector('[aria-label="Task header"]')?.textContent).not.toContain(
    "Disk summary",
  );
  await empty.unmount();
  screenSession.supportsTaskThreads = false;
});

it("keeps the mic and Send in the toolbar row beside the real model pill with a long name, at full size", async () => {
  models.main = {
    label: "a-very-long-provider/model-name-that-does-not-fit-a-narrow-phone",
    accessibilityLabel: "GOAT Bot model",
    items: [],
    disabled: false,
    select: vi.fn(),
  };
  // A chat with somewhere to send has a mic.
  screenSession.sending = { environmentId: "env", threadId: "bot" };
  const view = await render(<GoatBotScreen visible />);
  try {
    await typeInto(view.container, "Check the disks");
    const send = view.container.querySelector('[aria-label="Send message"]');
    // The second row: + and the model on the left, then the mic and Send as one fixed group.
    const trailing = send?.parentElement;
    const row = trailing?.parentElement;
    const pill = row?.querySelector('[aria-label="GOAT Bot model"]');
    const menu = pill?.parentElement;
    // On a 1-line row, the model control stays compact icon-only (never flashing a long raw slug).
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toBe("");
    // The menu wrapper still yields when expanded; GoatBotModelPill.test pins the capped, one-line name inside.
    expect(JSON.parse(menu?.getAttribute("data-style") ?? "null")).toMatchObject({
      flexShrink: 1,
      minWidth: 0,
    });
    // The model comes before the mic and Send in the same row; they end it and never shrink, and
    // Send keeps its 44-point target.
    expect(trailing?.contains(menu ?? null)).toBe(false);
    expect(row?.lastElementChild).toBe(trailing);
    expect(trailing?.getAttribute("data-class")).toContain("shrink-0");
    expect(trailing?.querySelector('[aria-label="Start dictation"]')).not.toBeNull();
    expect(trailing?.lastElementChild).toBe(send);
    expect(send?.getAttribute("data-class")).toContain("size-[44px]");
    expect(send?.getAttribute("data-class")).toContain("shrink-0");
  } finally {
    await view.unmount();
    models.main = null;
    screenSession.sending = undefined;
  }
});

it("keeps the person's messages, Send and a picked answer neutral in a member's chat; its color stays on its avatar (FE-COLOR-RESTRAINT-01)", async () => {
  const you: GoatBotRow = {
    kind: "user",
    id: "you",
    text: "Check the disks",
    createdAt: "2026-11-11T10:00:00Z",
    firstInGroup: true,
    groupPosition: "single",
    sendKey: null,
    requestKey: null,
    delivery: { state: "sent" },
    showReceipt: false,
  } as GoatBotRow;
  const update: GoatBotRow = {
    ...bot,
    id: "update",
    text: "Disks look fine",
    createdAt: "2026-11-11T09:00:00Z",
    tone: "reply",
    options: [],
    proactive: true,
  };
  const asked: GoatBotRow = {
    ...bot,
    id: "asked",
    text: "Which project?",
    createdAt: "2026-11-11T09:30:00Z",
    tone: "question",
    options: [],
    choices: ["server", "web"],
    answer: "web",
    answerIndex: 1,
  };
  const member = (color: string | undefined) =>
    ({
      botId: "scout",
      name: "Scout",
      role: "member",
      environmentId: "env",
      sessionThreadId: "scout-thread",
      state: "active",
      avatar: null,
      ...(color === undefined ? {} : { color }),
    }) as unknown as import("@goat2/contracts").BotProfile;
  const style = (node: Element | null | undefined) =>
    JSON.parse(node?.getAttribute("data-style") ?? "null") as Record<string, unknown> | null;
  for (const color of ["#1d3a8a", "#D9A21B", undefined]) {
    screenSession.rows = [update, asked, you];
    const profile = color === undefined ? undefined : member(color);
    const view = await render(<GoatBotScreen visible member={profile} />);
    try {
      await typeInto(view.container, "More");
      const spans = [...view.container.querySelectorAll("span")];
      const text = spans.find((node) => node.textContent === "Check the disks");
      const pill = [...view.container.querySelectorAll("div[data-style]")].find(
        (node) => style(node)?.borderRadius === 20 && node.contains(text ?? null),
      );
      expect(pill?.getAttribute("data-class"), color).toContain("bg-goat-person-message");
      expect(style(pill)?.backgroundColor, color).toBeUndefined();
      expect(style(text)?.color, color).toBeUndefined();
      const sendFill = view.container.querySelector('[aria-label="Send message"] div');
      expect(sendFill?.getAttribute("data-class"), color).toContain("bg-composer-send");
      expect(style(sendFill)?.backgroundColor, color).toBeUndefined();
      const letter = spans.find((node) => node.textContent === "B");
      expect(letter?.parentElement?.getAttribute("data-class"), color).toContain(
        "bg-goat-person-message",
      );
      expect(style(letter?.parentElement)?.backgroundColor, color).toBeUndefined();
      expect(style(letter)?.color, color).toBeUndefined();
      // The member's color is who is speaking: it stays on the avatar beside its update.
      const avatarFills = [...view.container.querySelectorAll("div[data-style]")]
        .map((node) => style(node)?.backgroundColor)
        .filter((fill) => fill !== undefined);
      expect(avatarFills, color).toEqual(color === undefined ? [] : [color.toUpperCase()]);
    } finally {
      await view.unmount();
      screenSession.rows = [];
    }
  }
});

it("redraws messages already shown when the member's color changes", async () => {
  const you = {
    kind: "user",
    id: "you",
    text: "Here",
    attachments: [{ id: "a1", type: "file", name: "notes.txt" }],
    createdAt: "2026-11-11T10:00:00Z",
    firstInGroup: true,
    groupPosition: "single",
    sendKey: null,
    requestKey: null,
    delivery: { state: "sent" },
    showReceipt: false,
  } as unknown as GoatBotRow;
  const member = (color: string) =>
    ({
      botId: "scout",
      name: "Scout",
      role: "member",
      environmentId: "env",
      sessionThreadId: "scout-thread",
      state: "active",
      avatar: null,
      color,
    }) as unknown as import("@goat2/contracts").BotProfile;
  screenSession.rows = [you];
  const view = await render(<GoatBotScreen visible member={member("#1D3A8A")} />);
  try {
    const first = list.props?.extraData;
    expect(first).toBeDefined();
    // A fresh profile object with the same color keeps the rows as they are.
    await view.rerender(<GoatBotScreen visible member={member("#1d3a8a")} />);
    expect(list.props?.extraData).toBe(first);
    await view.rerender(<GoatBotScreen visible member={member("#D9A21B")} />);
    expect(list.props?.extraData).not.toBe(first);
  } finally {
    await view.unmount();
    screenSession.rows = [];
  }
});

it("removes starter chips as soon as the first user message appears", async () => {
  Object.assign(screenSession, { rows: [], availability: "ready", historyLoading: false, homeConnected: true, canSend: true });
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(view.container.querySelector('[aria-label="Research & summarize"]')).not.toBeNull();
    screenSession.rows = [{
      kind: "user", id: "first", text: "Hello", attachments: [], createdAt: "2026-11-11T10:00:00Z",
      firstInGroup: true, groupPosition: "single", sendKey: null, requestKey: null,
      delivery: { state: "sent" }, showReceipt: false,
    } as unknown as GoatBotRow];
    await view.rerender(<GoatBotScreen visible />);
    expect(view.container.querySelector('[aria-label="Research & summarize"]')).toBeNull();
  } finally {
    screenSession.rows = [];
    await view.unmount();
  }
});

it("tells loading, offline, a failure and an empty chat apart, inviting a message only when one can be read and sent (UX-STATE-01)", async () => {
  const emptyChat = async (state: Partial<typeof screenSession>) => {
    Object.assign(screenSession, { rows: [], ...state });
    const view = await render(<GoatBotScreen visible />);
    const found = {
      text: view.container.textContent ?? "",
      loading: view.container.querySelector('[aria-label="Loading messages"]') !== null,
    };
    await view.unmount();
    return found;
  };
  const invite = "Ask GOAT Bot for anything";
  try {
    const connecting = await emptyChat({ availability: "connecting", historyLoading: true });
    expect(connecting.loading).toBe(false);
    expect(connecting.text).toContain("Connecting to machine…");
    expect(connecting.text).not.toContain(invite);
    for (const state of [
      { availability: "ready", historyLoading: true },
    ]) {
      const shown = await emptyChat(state);
      expect(shown.loading, state.availability).toBe(true);
      expect(shown.text, state.availability).toContain("Loading messages…");
      expect(shown.text, state.availability).not.toContain(invite);
    }
    for (const availability of ["offline", "home_offline"]) {
      const shown = await emptyChat({ availability, historyLoading: false, homeConnected: false });
      expect(shown.loading, availability).toBe(false);
      expect(shown.text, availability).toContain(
        "Messages show here once GOAT Bot's computer is back online.",
      );
      expect(shown.text, availability).not.toContain(invite);
    }
    const failed = await emptyChat({ availability: "error", homeConnected: true });
    expect(failed.text).toContain("Couldn't load messages from GOAT Bot.");
    expect(failed.text).not.toContain(invite);
    expect(failed.loading).toBe(false);
    // The bot is ready but its conversation failed to arrive: a failure, never an empty chat.
    const historyFailed = await emptyChat({ availability: "ready", historyFailed: true });
    expect(historyFailed.text).toContain("Couldn't load messages from GOAT Bot.");
    expect(historyFailed.text).not.toContain(invite);
    expect(historyFailed.loading).toBe(false);
    screenSession.historyFailed = false;
    const ready = await emptyChat({ availability: "ready" });
    expect(ready.text).toContain(invite);
    expect(ready.loading).toBe(false);
  } finally {
    Object.assign(screenSession, {
      availability: "ready",
      historyLoading: false,
      historyFailed: false,
      homeConnected: true,
      rows: [],
    });
  }
});
