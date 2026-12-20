import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

import type { GoatBotVisitSnapshot } from "./useGoatBotVisitSnapshot";

const route = vi.hoisted(() => ({
  focused: true,
  foreground: true,
  active: true,
  shell: null as null | { lastVisitedAt?: string | null },
  preview: null as null | { unread: boolean; at: string },
  visit: vi.fn(),
  resume: vi.fn(),
  sendQueued: null as null | ((target: { environmentId: string; threadId: string }) => unknown),
  snapshot: undefined as GoatBotVisitSnapshot | null | undefined,
  threadId: "bot-thread",
  member: null as null | {
    botId: string;
    environmentId: string;
    sessionThreadId: string;
    chatTabs?: ReadonlyArray<{ threadId: string; closedAt?: string }>;
  },
  main: null as null | {
    botId: string;
    environmentId: string;
    sessionThreadId: string;
    chatTabs?: ReadonlyArray<{ threadId: string; closedAt?: string }>;
  },
  memberPreview: null as null | { unread: boolean; at: string },
  previewRefs: [] as unknown[],
  screenForeground: undefined as boolean | undefined,
  screenSeen: undefined as boolean | undefined,
  screenTask: undefined as string | undefined,
  screenMember: undefined as string | null | undefined,
  connected: true,
  refusedBy: null as string | null,
  historyStatus: "live" as string,
  historyError: null as unknown,
  historyReads: [] as string[],
  underOwnSheet: undefined as boolean | undefined,
  // The root stack: this chat's route and whatever was pushed over it.
  stack: [{ key: "bot-route", name: "GoatBot" }] as Array<{ key: string; name: string }>,
  // Whose settings session the presented sheet shows.
  sheetOwner: null as string | null,
  // The stack's index when a test sets one; the top route otherwise.
  navIndex: null as number | null,
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  BackHandler: { addEventListener: () => ({ remove: () => {} }) },
  Keyboard: { isVisible: () => false, dismiss: () => {} },
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: { isVisible: () => false, dismiss: vi.fn() },
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: (props: { children?: ReactNode }) => <div>{props.children}</div> },
  Easing: { bezier: () => "ease", inOut: (fn: unknown) => fn, ease: "ease" },
  ReduceMotion: { System: "system" },
  useReducedMotion: () => true,
  useSharedValue: (initial: number) => ({ value: initial }),
  useAnimatedStyle: (fn: () => Record<string, unknown>) => fn(),
  withRepeat: (v: unknown) => v,
  withSequence: (...steps: ReadonlyArray<unknown>) => steps[steps.length - 1],
  withTiming: (v: unknown) => v,
  cancelAnimation: () => {},
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => route.focused,
  useNavigation: () => ({ canGoBack: () => false, goBack: () => {}, dispatch: () => {} }),
  useRoute: () => ({ key: "bot-route" }),
  useNavigationState: <T,>(select: (state: { index: number; routes: typeof route.stack }) => T) =>
    select({ index: route.navIndex ?? route.stack.length - 1, routes: route.stack }),
}));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotPresentedSettingsOwner: () => route.sheetOwner }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => route.active && route.foreground,
  useAppForeground: () => route.foreground,
}));
vi.mock("@goat2/client-runtime/environment", () => ({
  scopeThreadRef: (environmentId: string, threadId: string) => ({ environmentId, threadId }),
}));
vi.mock(import("@goat2/client-runtime/goatBot"), async (original) => ({
  decodeBotAttentionRequest: (await original()).decodeBotAttentionRequest,
  goatBotName: () => "GOAT Bot",
  goatBotRefusedText: (await original()).goatBotRefusedText,
}));
vi.mock("../../state/entities", () => ({ useThreadShell: () => route.shell }));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    threadEnvironment: { visit: "visit", resumeThreadQueue: "resume" },
    environmentThreadDetails: {
      statusAtom: (ref: { threadId: string }) => {
        route.historyReads.push(`status:${ref.threadId}`);
        return Atom.make(route.historyStatus);
      },
      errorAtom: (ref: { threadId: string }) => {
        route.historyReads.push(`error:${ref.threadId}`);
        return Atom.make(route.historyError);
      },
    },
  };
});
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: (command: string) => command === "resume" ? route.resume : route.visit }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({
    botRef: { environmentId: "env", threadId: route.threadId },
    environments: [{ environmentId: "env", connected: route.connected }],
  }),
}));
vi.mock("./useMobileBotPreview", () => ({
  useMobileBotPreview: (ref: { threadId: string } | null) => {
    route.previewRefs.push(ref);
    return route.member !== null && ref?.threadId === route.member.sessionThreadId
      ? route.memberPreview
      : route.preview;
  },
}));
vi.mock("./useMobileBotRoster", () => ({
  useMobileGoatBotMember: (botId?: string) => ({
    member: botId === undefined ? null : route.member,
    main: route.main,
    missing: false,
    refusedBy: route.refusedBy,
  }),
}));
vi.mock("./useMobileBotManage", () => ({ useMobileBotManage: () => ({ canManage: false }) }));
vi.mock("./GoatBotScreen", () => ({
  GoatBotScreen: (props: {
    readSnapshot?: GoatBotVisitSnapshot | null;
    foreground?: boolean;
    seen?: boolean;
    taskId?: string;
    member?: { botId: string } | null;
    ownSheet?: { routeKey: string; coveringOwner: string | null };
    onSendQueuedNow?: (target: { environmentId: string; threadId: string }) => unknown;
  }) => {
    route.snapshot = props.readSnapshot;
    route.sendQueued = props.onSendQueuedNow ?? null;
    route.screenForeground = props.foreground;
    route.screenSeen = props.seen;
    // The route hands the session the owner of a sheet over it that it may keep the chat drawn for.
    route.underOwnSheet = props.ownSheet === undefined ? undefined : props.ownSheet.coveringOwner !== null;
    route.screenTask = props.taskId;
    route.screenMember = props.member === undefined ? undefined : (props.member?.botId ?? null);
    return null;
  },
}));

import { GoatBotRouteScreen } from "./GoatBotRouteScreen";
import {
  holdRoutePreloads,
  resetDetailRoutePreloadsForTests,
  scheduleDetailRouteGroupPreload,
} from "../../deferred-route-screens";
import { OPENING_CHAT_PRELOAD_HOLD_MAX_MS } from "./GoatBotRouteScreen";

const at = (minute: number) => `2026-11-11T10:${String(minute).padStart(2, "0")}:00.000Z`;
type RouteProps = Parameters<typeof GoatBotRouteScreen>[0];
// The shell hands the route its warmup hold (deferred-route-screens, covered in instantRoute.test).
const props = { route: { params: {} }, holdRouteWarmups: holdRoutePreloads } as unknown as RouteProps;

async function mount() {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  const show = () => act(async () => root.render(<GoatBotRouteScreen {...props} />));
  await show();
  return { show, unmount: () => act(async () => root.unmount()) };
}

it("dispatches queued messages to the selected environment and thread", async () => {
  route.resume.mockClear();
  const view = await mount();
  await act(async () => route.sendQueued?.({ environmentId: "other-env", threadId: "other-thread" }));
  expect(route.resume).toHaveBeenCalledWith({ environmentId: "other-env", input: { threadId: "other-thread" } });
  await view.unmount();
});

it("does not count a reply that arrived while the app was in the background as read, and marks it on return", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "bg-thread" });
  route.visit.mockClear();
  route.shell = { lastVisitedAt: at(1) };
  route.preview = { unread: true, at: at(2) };
  const view = await mount();
  expect(route.visit).toHaveBeenLastCalledWith(
    expect.objectContaining({ input: { threadId: "bg-thread", visitedAt: at(2) } }),
  );
  route.shell = { lastVisitedAt: at(2) };
  await view.show();
  route.visit.mockClear();
  // The app goes to the background; the bot replies there.
  route.foreground = false;
  await view.show();
  route.preview = { unread: true, at: at(9) };
  await view.show();
  expect(route.visit).not.toHaveBeenCalled();
  expect(route.snapshot).toBeNull();
  // Back in the app: a fresh read position, so the reply is new.
  route.foreground = true;
  await view.show();
  expect(route.snapshot).toMatchObject({ readUpTo: at(2), newestAtOpen: at(9) });
  await view.unmount();
});

it("keeps the unread boundary across a moment of inactivity, writes no visit then, and marks replies that came", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "cc-thread" });
  route.visit.mockClear();
  route.shell = { lastVisitedAt: at(1) };
  route.preview = { unread: true, at: at(2) };
  const view = await mount();
  const opened = route.snapshot;
  expect(opened).toMatchObject({ readUpTo: at(1), newestAtOpen: at(2) });
  // The visit is written, so the server's read position moves to the newest message.
  route.shell = { lastVisitedAt: at(2) };
  await view.show();
  route.visit.mockClear();
  // Control Center opens: the app is inactive but still in the foreground; the bot replies.
  route.active = false;
  await view.show();
  route.preview = { unread: true, at: at(9) };
  await view.show();
  expect(route.visit).not.toHaveBeenCalled();
  expect(route.snapshot).toMatchObject({ key: opened?.key, readUpTo: at(1) });
  // Back: the same visit and boundary, and the reply from the inactive moment is new too.
  route.active = true;
  await view.show();
  expect(route.snapshot).toMatchObject({
    key: opened?.key,
    readUpTo: at(1),
    newestAtOpen: at(2),
    away: [{ after: at(2), upTo: at(9) }],
  });
  await view.unmount();
});

const BOT = { key: "bot-route", name: "GoatBot" };
const SHEET = { key: "sheet", name: "ThreadSettingsSheet" };
const MODELS = { key: "models", name: "ThreadModelPicker" };
// A settings session this route presented (goatBotSettingsOwnerId); the session checks the rest.
const OWN = JSON.stringify(["goat-bot", "bot-route", "env", "sheet-thread", "main"]);

it("keeps the visit and the chat drawn under its own model sheet, marks nothing read there, and reads what came on return", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "sheet-thread" });
  route.stack = [BOT];
  route.visit.mockClear();
  route.shell = { lastVisitedAt: at(1) };
  route.preview = { unread: true, at: at(2) };
  const view = await mount();
  const opened = route.snapshot;
  expect(opened).toMatchObject({ readUpTo: at(1), newestAtOpen: at(2) });
  route.shell = { lastVisitedAt: at(2) };
  await view.show();
  route.visit.mockClear();
  // The Reasoning sheet is pushed over the chat, then the model list over the sheet; a reply lands.
  route.focused = false;
  route.stack = [BOT, SHEET];
  route.sheetOwner = OWN;
  await view.show();
  expect(route.snapshot).toMatchObject({ key: opened?.key, readUpTo: at(1), newestAtOpen: at(2) });
  expect(route.underOwnSheet).toBe(true);
  expect(route.screenSeen).toBe(false);
  route.stack = [BOT, SHEET, MODELS];
  route.preview = { unread: true, at: at(5) };
  await view.show();
  expect(route.underOwnSheet).toBe(true);
  expect(route.visit).not.toHaveBeenCalled();
  expect(route.snapshot).toMatchObject({ key: opened?.key, readUpTo: at(1) });
  // The sheet closes: the same visit and "New" boundary, the reply that came under it is new, and it is read now.
  route.focused = true;
  route.stack = [BOT];
  route.sheetOwner = null;
  await view.show();
  expect(route.underOwnSheet).not.toBe(true);
  expect(route.snapshot).toMatchObject({
    key: opened?.key,
    readUpTo: at(1),
    newestAtOpen: at(2),
    away: [{ after: at(2), upTo: at(5) }],
  });
  expect(route.visit).toHaveBeenLastCalledWith(
    expect.objectContaining({ input: { threadId: "sheet-thread", visitedAt: at(5) } }),
  );
  await view.unmount();
});

it("ends the visit and lets the chat go when anything but its own sheet covers it", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "covered-thread" });
  route.stack = [BOT];
  route.visit.mockClear();
  route.shell = { lastVisitedAt: at(1) };
  route.preview = { unread: true, at: at(2) };
  const view = await mount();
  expect(route.snapshot).not.toBeNull();
  route.focused = false;
  route.sheetOwner = OWN;
  const covers = [
    // A thread opened over the chat, and a sheet that thread opened.
    [BOT, { key: "thread", name: "Thread" }],
    [BOT, { key: "thread", name: "Thread" }, SHEET],
    // Another bot screen (a task) opened over this one, and its own sheet.
    [BOT, { key: "task", name: "GoatBot" }, SHEET],
    // Some other sheet straight over the chat.
    [BOT, { key: "queue", name: "ThreadQueue" }],
    // The model list alone is not the sheet this chat opens first.
    [BOT, MODELS],
    // A second sheet, or a second model list, is not the one the chat's control opened.
    [BOT, SHEET, SHEET],
    [BOT, SHEET, MODELS, MODELS],
    [BOT, SHEET, MODELS, { key: "thread", name: "Thread" }],
  ];
  for (const stack of covers) {
    route.stack = stack;
    await view.show();
    expect(route.underOwnSheet).not.toBe(true);
    expect(route.snapshot).toBeNull();
  }
  // Its own sheet's place, but a session another route or a thread presented, or none.
  route.stack = [BOT, SHEET];
  const otherRoute = JSON.stringify(["goat-bot", "bot-route-2", "env", "sheet-thread", "main"]);
  for (const owner of [otherRoute, "goat-bot:env:main", "thread:env:t1", null]) {
    route.sheetOwner = owner;
    await view.show();
    expect(route.underOwnSheet).not.toBe(true);
    expect(route.snapshot).toBeNull();
  }
  route.sheetOwner = OWN;
  // The stack's index is below the routes listed over the chat (one is on its way out).
  route.stack = [BOT, SHEET, { key: "thread", name: "Thread" }];
  route.navIndex = 1;
  await view.show();
  expect(route.underOwnSheet).not.toBe(true);
  route.navIndex = null;
  route.stack = [BOT, SHEET];
  // The app goes to the background under its own sheet: the visit ends there too.
  route.foreground = false;
  await view.show();
  expect(route.underOwnSheet).not.toBe(true);
  expect(route.snapshot).toBeNull();
  expect(route.visit).toHaveBeenCalledTimes(1);
  route.foreground = true;
  route.stack = [BOT];
  route.sheetOwner = null;
  await view.unmount();
});

it("keeps its own read position for a server that does not track visits", async () => {
  route.stack = [{ key: "bot-route", name: "GoatBot" }];
  Object.assign(route, {
    focused: true,
    foreground: true,
    active: true,
    threadId: "old-server-thread",
  });
  route.visit.mockClear();
  route.shell = {};
  route.preview = { unread: true, at: at(3) };
  const view = await mount();
  expect(route.snapshot).toMatchObject({ readUpTo: null });
  route.focused = false;
  await view.show();
  route.preview = { unread: true, at: at(7) };
  await view.show();
  route.focused = true;
  await view.show();
  // Read up to what was there while the chat was open, so the later reply is marked.
  expect(route.snapshot).toMatchObject({ readUpTo: at(3), newestAtOpen: at(7) });
  expect(route.visit).not.toHaveBeenCalled();
  await view.unmount();
});
it("records a member chat's visit against the member's own conversation while it is seen", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "main-thread" });
  route.visit.mockClear();
  route.member = { botId: "scout", environmentId: "env", sessionThreadId: "scout-thread" };
  route.shell = { lastVisitedAt: at(1) };
  route.preview = { unread: true, at: at(3) };
  route.memberPreview = { unread: true, at: at(5) };
  const root = createRoot(document.createElement("div"));
  const member = { route: { params: { botId: "scout" } } } as unknown as RouteProps;
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  // The member's own read position is taken before its visit is written, for its "New" marker.
  expect(route.snapshot).toMatchObject({ readUpTo: at(1), newestAtOpen: at(5) });
  // The member's newest message is read, in its own conversation; the main chat is not touched.
  expect(route.visit).toHaveBeenCalledTimes(1);
  expect(route.visit).toHaveBeenCalledWith(
    expect.objectContaining({ input: { threadId: "scout-thread", visitedAt: at(5) } }),
  );
  // Control Center opens (inactive, still in the foreground) and Scout replies: not read.
  route.visit.mockClear();
  route.active = false;
  route.memberPreview = { unread: true, at: at(6) };
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  expect(route.visit).not.toHaveBeenCalled();
  // Back: the reply is read now.
  route.active = true;
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  expect(route.visit).toHaveBeenCalledWith(
    expect.objectContaining({ input: { threadId: "scout-thread", visitedAt: at(6) } }),
  );
  // Not seen in the background, and nothing more to mark once read.
  route.visit.mockClear();
  route.foreground = false;
  route.memberPreview = { unread: true, at: at(7) };
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  expect(route.visit).not.toHaveBeenCalled();
  route.foreground = true;
  route.memberPreview = { unread: false, at: at(7) };
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  expect(route.visit).not.toHaveBeenCalled();
  await act(async () => root.unmount());
  route.member = null;
  route.memberPreview = null;
});

it("tells the chat when the app is in the background, so it stops reading GOAT Bot's steps", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "fg-thread" });
  const view = await mount();
  expect(route.screenForeground).toBe(true);
  route.foreground = false;
  await view.show();
  expect(route.screenForeground).toBe(false);
  route.foreground = true;
  await view.show();
  expect(route.screenForeground).toBe(true);
  await view.unmount();
});

it("opens the task an ask names in its own bot's chat, whether or not the work list still has it", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "ask-thread" });
  route.member = { botId: "scout", environmentId: "env", sessionThreadId: "scout-thread" };
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  const asked = {
    route: { params: { botId: "scout", taskId: "task-s" } },
  } as unknown as RouteProps;
  await act(async () => root.render(<GoatBotRouteScreen {...asked} />));
  expect(route.screenTask).toBe("task-s");
  expect(route.screenMember).toBe("scout");
  await act(async () => root.unmount());
  route.member = null;
});

it("tells the chat what it shows is seen only while focused and the app is active", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "seen-thread" });
  const view = await mount();
  expect(route.screenSeen).toBe(true);
  // Control Center: still in the foreground, but inactive, so a task is not marked read.
  route.active = false;
  await view.show();
  expect(route.screenSeen).toBe(false);
  route.active = true;
  await view.show();
  expect(route.screenSeen).toBe(true);
  route.foreground = false;
  await view.show();
  expect(route.screenSeen).toBe(false);
  route.foreground = true;
  route.focused = false;
  await view.show();
  expect(route.screenSeen).toBe(false);
  route.focused = true;
  await view.unmount();
});

it("writes no visit while the bot's computer is offline, and writes it once the computer is back with the chat still seen", async () => {
  Object.assign(route, { focused: true, foreground: true, active: true, threadId: "main-thread" });
  route.visit.mockClear();
  route.member = { botId: "scout", environmentId: "env", sessionThreadId: "scout-thread" };
  route.shell = { lastVisitedAt: at(1) };
  route.memberPreview = { unread: true, at: at(5) };
  route.connected = false;
  const root = createRoot(document.createElement("div"));
  const member = { route: { params: { botId: "scout" } } } as unknown as RouteProps;
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  expect(route.visit).not.toHaveBeenCalled();
  route.connected = true;
  await act(async () => root.render(<GoatBotRouteScreen {...member} />));
  expect(route.visit).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ input: { threadId: "scout-thread", visitedAt: at(5) } }),
  );
  await act(async () => root.unmount());
  route.member = null;
  route.memberPreview = null;
});

it("shows access refusal instead of a loading skeleton after the member is purged", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const memberProps = { route: { params: { botId: "scout" } } } as unknown as RouteProps;
  try {
    route.member = { environmentId: "env", botId: "scout", sessionThreadId: "scout-chat" };
    await act(async () => root.render(<GoatBotRouteScreen {...memberProps} />));
    expect(route.screenMember).toBe("scout");
    route.member = null;
    route.refusedBy = "Office";
    await act(async () => root.render(<GoatBotRouteScreen {...memberProps} />));
    expect(container.textContent).toContain("GOAT on Office did not accept this device");
    expect(container.textContent).not.toContain("Loading");
  } finally {
    route.refusedBy = null;
    route.member = null;
    await act(async () => root.unmount());
  }
});

// Idle route warmups evaluate whole route module graphs on the JS thread. While a tapped chat's
// history is still arriving they wait, so the snapshot and the first touch are not queued behind them.
function openChat(status: string, options: { connected?: boolean; error?: unknown } = {}) {
  resetDetailRoutePreloadsForTests();
  Object.assign(route, {
    focused: true,
    foreground: true,
    active: true,
    connected: options.connected ?? true,
    threadId: "opening-thread",
    historyStatus: status,
    historyError: options.error ?? null,
  });
  route.member = null;
  route.shell = { lastVisitedAt: at(1) };
  route.preview = { unread: false, at: at(1) };
  const idle: Array<() => void> = [];
  const warm = vi.fn();
  return {
    warm,
    schedule: () => scheduleDetailRouteGroupPreload("goat-bot", (run) => idle.push(run), warm),
    flushIdle: () => {
      for (let run = idle.shift(); run; run = idle.shift()) run();
    },
  };
}

it("parks idle route warmups while the opened chat's history is still arriving, then runs each once", async () => {
  for (const status of ["empty", "synchronizing"]) {
    const chat = openChat(status);
    const view = await mount();
    chat.schedule();
    chat.flushIdle();
    expect(chat.warm, status).not.toHaveBeenCalled();
    route.historyStatus = "live";
    await view.show();
    chat.flushIdle();
    expect(chat.warm, status).toHaveBeenCalledExactlyOnceWith("goat-bot");
    await view.unmount();
  }
  route.historyStatus = "live";
});

it("does not park warmups for a chat with nothing on its way: live, cached after an error, failed, or offline", async () => {
  const cases = [
    { status: "live" },
    { status: "cached", error: "stream closed" },
    { status: "empty", error: "not found" },
    { status: "synchronizing", connected: false },
  ];
  for (const { status, ...options } of cases) {
    const chat = openChat(status, options);
    const view = await mount();
    chat.schedule();
    chat.flushIdle();
    expect(chat.warm, JSON.stringify({ status, ...options })).toHaveBeenCalledExactlyOnceWith("goat-bot");
    await view.unmount();
  }
  Object.assign(route, { historyStatus: "live", historyError: null, connected: true });
});

it("releases parked warmups when the person leaves the chat before its history arrives", async () => {
  const blurred = openChat("synchronizing");
  const view = await mount();
  blurred.schedule();
  blurred.flushIdle();
  expect(blurred.warm).not.toHaveBeenCalled();
  route.focused = false;
  await view.show();
  blurred.flushIdle();
  expect(blurred.warm).toHaveBeenCalledExactlyOnceWith("goat-bot");
  await view.unmount();

  const closed = openChat("synchronizing");
  const reopened = await mount();
  closed.schedule();
  closed.flushIdle();
  expect(closed.warm).not.toHaveBeenCalled();
  await reopened.unmount();
  closed.flushIdle();
  expect(closed.warm).toHaveBeenCalledExactlyOnceWith("goat-bot");
  route.historyStatus = "live";
});

it("stops parking warmups after a bounded wait when the history never settles", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const chat = openChat("synchronizing");
    const view = await mount();
    chat.schedule();
    chat.flushIdle();
    await act(async () => vi.advanceTimersByTime(OPENING_CHAT_PRELOAD_HOLD_MAX_MS - 1));
    chat.flushIdle();
    expect(chat.warm).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(1));
    chat.flushIdle();
    expect(chat.warm).toHaveBeenCalledExactlyOnceWith("goat-bot");
    await view.unmount();
  } finally {
    vi.useRealTimers();
    route.historyStatus = "live";
  }
});

it("gives each arriving chat its own hold and bound when the route moves from one to the next", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const chat = openChat("synchronizing");
    route.threadId = "arriving-a";
    const view = await mount();
    chat.schedule();
    chat.flushIdle();
    await act(async () => vi.advanceTimersByTime(OPENING_CHAT_PRELOAD_HOLD_MAX_MS - 1_000));
    // The same route now shows another conversation whose history is also still arriving.
    route.threadId = "arriving-b";
    await view.show();
    await act(async () => vi.advanceTimersByTime(2_000));
    chat.flushIdle();
    expect(chat.warm).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(OPENING_CHAT_PRELOAD_HOLD_MAX_MS - 2_000));
    chat.flushIdle();
    expect(chat.warm).toHaveBeenCalledExactlyOnceWith("goat-bot");
    await view.unmount();
  } finally {
    vi.useRealTimers();
    route.historyStatus = "live";
  }
});

it("parks nothing when the shown bot has several open chats, since the route cannot tell which one shows", async () => {
  const tabs = [{ threadId: "opening-thread" }, { threadId: "side-chat" }];
  const main = openChat("synchronizing");
  route.main = { botId: "main", environmentId: "env", sessionThreadId: "opening-thread", chatTabs: tabs };
  const mainView = await mount();
  main.schedule();
  main.flushIdle();
  expect(main.warm).toHaveBeenCalledExactlyOnceWith("goat-bot");
  await mainView.unmount();

  // A closed side chat leaves one open chat, so the shown conversation is known again.
  const closed = openChat("synchronizing");
  route.main = {
    botId: "main",
    environmentId: "env",
    sessionThreadId: "opening-thread",
    chatTabs: [{ threadId: "side-chat", closedAt: at(2) }],
  };
  const closedView = await mount();
  closed.schedule();
  closed.flushIdle();
  expect(closed.warm).not.toHaveBeenCalled();
  await closedView.unmount();
  closed.flushIdle();
  route.main = null;

  // A named member keeps its own chat: one open chat parks, several do not.
  const memberProps = { route: { params: { botId: "scout" } }, holdRouteWarmups: holdRoutePreloads } as unknown as RouteProps;
  for (const [chatTabs, parks] of [[undefined, true], [[{ threadId: "scout-side" }], false]] as const) {
    const member = openChat("synchronizing");
    route.member = { botId: "scout", environmentId: "env", sessionThreadId: "scout-thread", chatTabs };
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<GoatBotRouteScreen {...memberProps} />));
    expect(route.screenMember).toBe("scout");
    member.schedule();
    member.flushIdle();
    expect(member.warm.mock.calls.length, JSON.stringify(chatTabs)).toBe(parks ? 0 : 1);
    await act(async () => root.unmount());
  }
  route.member = null;
  route.historyStatus = "live";
});

it("reads no history status while the hold cannot apply, and leaves the chat preview's reads alone", async () => {
  const tabs = [{ threadId: "opening-thread" }, { threadId: "side-chat" }];
  const cases: ReadonlyArray<readonly [string, () => void, Partial<RouteProps>?]> = [
    ["offscreen", () => { route.focused = false; }],
    ["background", () => { route.foreground = false; }],
    ["offline", () => { route.connected = false; }],
    ["several open chats", () => {
      route.main = { botId: "main", environmentId: "env", sessionThreadId: "opening-thread", chatTabs: tabs };
    }],
    ["no hold from the shell", () => {}, { holdRouteWarmups: undefined } as Partial<RouteProps>],
  ];
  for (const [label, setUp, override] of cases) {
    const chat = openChat("synchronizing");
    setUp();
    route.historyReads = [];
    route.previewRefs = [];
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<GoatBotRouteScreen {...props} {...override} />));
    expect(route.historyReads, label).toEqual([]);
    expect(route.previewRefs, label).toContainEqual({ environmentId: "env", threadId: "opening-thread" });
    chat.schedule();
    chat.flushIdle();
    expect(chat.warm, label).toHaveBeenCalledExactlyOnceWith("goat-bot");
    await act(async () => root.unmount());
    route.main = null;
  }
  // Shown, in the foreground and connected: the same conversation's status and error are read.
  openChat("synchronizing");
  route.historyReads = [];
  const view = await mount();
  expect(new Set(route.historyReads)).toEqual(new Set(["status:opening-thread", "error:opening-thread"]));
  await view.unmount();
  route.historyStatus = "live";
});

it("composes with Bot Home's roster hold: parked work waits for whichever hold ends last", async () => {
  // holdConversationRoutePreloads (Bot Home's roster hold) wraps this same counter.
  for (const order of ["roster first", "history first"] as const) {
    const chat = openChat("synchronizing");
    const roster = holdRoutePreloads();
    const view = await mount();
    chat.schedule();
    chat.flushIdle();
    if (order === "roster first") {
      roster();
      chat.flushIdle();
      expect(chat.warm, order).not.toHaveBeenCalled();
      route.historyStatus = "live";
      await view.show();
    } else {
      route.historyStatus = "live";
      await view.show();
      chat.flushIdle();
      expect(chat.warm, order).not.toHaveBeenCalled();
      roster();
    }
    chat.flushIdle();
    expect(chat.warm, order).toHaveBeenCalledExactlyOnceWith("goat-bot");
    roster();
    await view.unmount();
    chat.flushIdle();
    expect(chat.warm, order).toHaveBeenCalledTimes(1);
  }
});
