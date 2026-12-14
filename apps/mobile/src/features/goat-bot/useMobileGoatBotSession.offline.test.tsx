import "./useMobileGoatBotSession.testHarness";
import type { BotProfile } from "@goat2/contracts";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { afterEach, beforeEach, expect, it } from "vite-plus/test";
import {
  bot,
  environment,
  harness,
  render,
  setupSession,
  unmountSession,
  view,
} from "./useMobileGoatBotSession.testHarness";
import { conversation } from "./useMobileGoatBotSession.fixtures";
import * as botSessions from "./useMobileGoatBotSession";
import { goatBotWorkListScope } from "./useKeptWhileOffline";

beforeEach(setupSession);
afterEach(unmountSession);

const hasTaskCard = () => view.session.rows.some((row) => row.kind === "task");

it("keeps the confirmed history through a reconnect when the saved reference lags", async () => {
  const a = EnvironmentId.make("lagging");
  const saved = { ...bot(a), threadId: ThreadId.make("older") };
  harness.botRef = saved;
  harness.environments = [environment(a)];
  await render();
  expect(view.session.threadId).toBe("bot");
  expect(view.session.canSend).toBe(true);
  harness.itemReads.length = 0;
  harness.environments = [{ ...environment(a, false), connecting: true }];
  await render();
  expect(view.session.sendThreadId).toBeNull();
  expect(view.session.canType).toBe(true);
  expect(view.session.onSend("waiting")).toBe(false);
  expect(view.session.threadId).toBe("bot");
  expect(harness.itemReads).not.toContain("older");
  harness.environments = [environment(a)];
  harness.permitted = false;
  harness.sessionState = AsyncResult.initial(true);
  await render();
  expect(view.session.threadId).toBe("bot");
  expect(view.session.canSend).toBe(false);
  harness.botRef = { ...saved, threadId: ThreadId.make("another") };
  await render();
  expect(view.session.threadId).toBe("another");
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("says the conversation is loading only while its connected history has not arrived, never over rows or offline (UX-STATE-01)", async () => {
  const a = EnvironmentId.make("env");
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  for (const status of ["empty", "synchronizing"]) {
    harness.historyStatus = status;
    await render();
    expect(view.session.historyLoading, status).toBe(true);
  }
  // An empty history that has arrived, live or from the cache, is an empty chat.
  for (const status of ["live", "cached"]) {
    harness.historyStatus = status;
    await render();
    expect(view.session.historyLoading, status).toBe(false);
  }
  // Rows already shown are never hidden behind a loading line.
  harness.historyStatus = "synchronizing";
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  await render();
  expect(view.session.historyLoading).toBe(false);
  // Offline, nothing more is on its way: the chat is offline, not loading.
  harness.items = [];
  harness.environments = [environment("env", false)];
  await render();
  expect(view.session.historyLoading).toBe(false);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("a connected history stream that failed before anything arrived is a failure, never stuck loading (S2b P2-1)", async () => {
  const a = EnvironmentId.make("env");
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  harness.historyStatus = "empty";
  harness.historyError = new Error("stream refused");
  await render();
  expect(view.session.historyLoading).toBe(false);
  expect(view.session.historyFailed).toBe(true);
  // Asked again, the error clears and the history is on its way once more.
  harness.historyError = null;
  await render();
  expect(view.session.historyLoading).toBe(true);
  expect(view.session.historyFailed).toBe(false);
  // Offline is offline, not a failure; and rows already shown are never hidden behind one.
  harness.historyError = new Error("stream refused");
  harness.environments = [environment("env", false)];
  await render();
  expect(view.session.historyFailed).toBe(false);
  harness.environments = [environment("env")];
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  await render();
  expect(view.session.historyFailed).toBe(false);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("Home lists the chat's work connected, or offline only with a list read before; opened offline cold, it has none (S2b P2-2)", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  harness.botRef = bot(a);
  harness.environments = [environment("env", false)];
  harness.lists = { "env/main": ["task-1"] };
  await render();
  expect(view.session.homeListsWork).toBe(false);
  harness.environments = [environment("env")];
  await render();
  expect(view.session.homeListsWork).toBe(true);
  // Read once, the list is kept for this computer and bot when it drops again.
  harness.environments = [environment("env", false)];
  await render();
  expect(view.session.homeListsWork).toBe(true);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("a task card the work list opens stays out of the chat while the computer is offline, for that computer and bot only (#3322)", async () => {
  const a = EnvironmentId.make("env");
  const b = EnvironmentId.make("env-b");
  harness.supportsTaskThreads = true;
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.botRef = bot(a);
  harness.environments = [environment("env"), environment("env-b")];
  harness.lists = { "env/main": ["task-1"] };
  await render();
  expect(hasTaskCard()).toBe(false);
  // Offline: the list is not read, and the last answer for this computer and bot still applies.
  harness.environments = [environment("env", false), environment("env-b", false)];
  await render();
  expect(hasTaskCard()).toBe(false);
  // Another bot on the same computer, then another computer: A's main list does not apply.
  view.member = {
    botId: "scout",
    role: "member",
    name: "Scout",
    environmentId: a,
    sessionThreadId: "thread-scout",
    state: "active",
  } as unknown as BotProfile;
  await render();
  expect(hasTaskCard()).toBe(true);
  view.member = null;
  harness.botRef = bot(b);
  await render();
  expect(hasTaskCard()).toBe(true);
  harness.botRef = bot(a);
  await render();
  expect(hasTaskCard()).toBe(false);
  // Back online, a fresh answer replaces the kept one, an empty answer included.
  harness.environments = [environment("env"), environment("env-b")];
  await render();
  expect(hasTaskCard()).toBe(false);
  harness.lists = { "env/main": [] };
  await render();
  expect(hasTaskCard()).toBe(true);
  harness.environments = [environment("env", false), environment("env-b", false)];
  await render();
  expect(hasTaskCard()).toBe(true);
  await botSessions.disposeMobileGoatBotEnvironment(a);
  await botSessions.disposeMobileGoatBotEnvironment(b);
});

it("keeps the work list per computer and bot and hands that same list to Home, across a thread change just before a drop (S2f P2-a)", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  harness.lists = { "env/main": ["task-1"] };
  await render();
  const listed = () => view.session.keptWork?.list.rows.map((row) => (row as { task: { taskId: string } }).task.taskId);
  expect(view.session.keptWork?.scope).toBe(goatBotWorkListScope("env", null));
  expect(listed()).toEqual(["task-1"]);
  // The bot's conversation moves to another thread in the render its computer drops.
  harness.botRef = { ...bot(a), threadId: "bot-2" as never };
  harness.environments = [environment("env", false)];
  await render();
  expect(view.session.homeListsWork).toBe(true);
  expect(hasTaskCard()).toBe(false);
  // Home gets the very list the chat leaves the card to.
  expect(view.session.keptWork?.scope).toBe(goatBotWorkListScope("env", null));
  expect(listed()).toEqual(["task-1"]);
  // A member's chat keeps its own list, never the main bot's.
  view.member = {
    botId: "scout",
    role: "member",
    name: "Scout",
    environmentId: a,
    sessionThreadId: "thread-scout",
    state: "active",
  } as unknown as BotProfile;
  await render();
  expect(view.session.keptWork).toBe(null);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("a task's own screen shows its card offline as it does online", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  harness.lists = { "env/main": ["task-1"] };
  view.taskId = "task-1" as never;
  await render();
  expect(hasTaskCard()).toBe(true);
  harness.environments = [environment("env", false)];
  await render();
  expect(hasTaskCard()).toBe(true);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("offline, a card the kept list never named still shows beside the hidden one, and a render that changes nothing keeps the rows", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  const [input, ack, card] = conversation({ environmentId: "env", threadId: "worker-1" });
  const cardItem = card!.item as Extract<
    NonNullable<typeof card>["item"],
    { type: "notification" }
  >;
  const other = {
    ...card!,
    position: 3,
    sourceItemId: "card-2",
    item: {
      ...cardItem,
      id: "card-2",
      ordinal: 3,
      ledgerTask: { ...cardItem.ledgerTask!, taskId: "task-2", title: "Tidy the logs" },
    },
  };
  harness.items = [input!, ack!, card!, other];
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  harness.lists = { "env/main": ["task-1"] };
  await render();
  harness.environments = [environment("env", false)];
  await render();
  const cards = () =>
    view.session.rows.flatMap((row) => (row.kind === "task" ? [row.card.key] : []));
  expect(cards()).toEqual(["task-2"]);
  // Nothing changed: the kept ids, and so the rows, are the same objects as before.
  const rows = view.session.rows;
  await render();
  expect(view.session.rows).toBe(rows);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("homeConnected follows the selected bot computer's connection, for the main bot and a member on it (#3427)", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  for (const member of [
    null,
    {
      botId: "scout",
      role: "member",
      name: "Scout",
      environmentId: a,
      sessionThreadId: "thread-scout",
      state: "active",
    } as unknown as BotProfile,
  ]) {
    view.member = member;
    harness.environments = [environment("env")];
    await render();
    expect(view.session.homeConnected).toBe(true);
    harness.environments = [environment("env", false)];
    await render();
    expect(view.session.homeConnected).toBe(false);
    harness.environments = [environment("env")];
    await render();
    expect(view.session.homeConnected).toBe(true);
  }
});
it("a computer that refused this phone is named as refusing it, not left offline (#3550, access)", async () => {
  harness.botRef = bot(EnvironmentId.make("env"));
  harness.environments = [{ ...environment("env", false), refused: true }];
  await render();
  expect(view.session.availability).toBe("offline");
  expect(view.session.refusedBy).toBe("env");
});

it("keeps availability connecting without flashing unsupported, offline, or permission during startup and reconnect, while preserving refusals and settled denials", async () => {
  const a = EnvironmentId.make("env");
  // 1. Cold start while preferences are loading: connecting, never unsupported.
  harness.loaded = false;
  harness.prefsLoading = true;
  await render();
  expect(view.session.availability).toBe("connecting");
  expect(view.session.canType).toBe(true);
  expect(view.session.canSend).toBe(false);
  // Failed preferences (loaded=false, prefsLoading=false): must NOT stay stuck in connecting.
  harness.prefsLoading = false;
  await render();
  expect(view.session.availability).toBe("unsupported");

  // 2. Actively connecting/reconnecting transport: connecting (not offline), unless refused.
  harness.loaded = true;
  harness.botRef = bot(a);
  harness.environments = [{ ...environment("env", false), connecting: true }];
  await render();
  expect(view.session.availability).toBe("connecting");

  // A refused computer stays refused/offline even while connecting is set.
  harness.environments = [{ ...environment("env", false), connecting: true, refused: true }];
  await render();
  expect(view.session.availability).toBe("offline");
  expect(view.session.refusedBy).toBe("env");
  expect(view.session.canType).toBe(false);

  // 3. Connected while sessionStateAtom is still Initial (phone_hello in flight): connecting, never permission flash.
  harness.environments = [environment("env", true)];
  harness.permitted = false;
  harness.sessionState = AsyncResult.initial(true);
  await render();
  expect(view.session.availability).toBe("connecting");

  // Once sessionState settles without permission, genuine permission denial reports immediately.
  harness.sessionState = AsyncResult.success({ scopes: [] });
  await render();
  expect(view.session.availability).toBe("permission");
  expect(view.session.canType).toBe(false);

  // Task-scoped refusal stays immediate permission even when sessionState is Initial.
  harness.supportsTaskThreads = true;
  harness.permitted = true;
  harness.taskScopedIngest = false;
  harness.sessionState = AsyncResult.initial(true);
  view.taskId = "task-1" as never;
  await render();
  expect(view.session.availability).toBe("permission");
  view.taskId = undefined;
  harness.taskScopedIngest = true;
  harness.sessionState = AsyncResult.success({ scopes: ["orchestration.operate"] });

  // 4. historySyncing is true only when cached rows are already visible and live catch-up is synchronizing.
  harness.items = conversation({ environmentId: "env", threadId: "worker-1" });
  harness.historyStatus = "synchronizing";
  await render();
  expect(view.session.historySyncing).toBe(true);
  harness.historyStatus = "live";
  await render();
  expect(view.session.historySyncing).toBe(false);
  harness.historyStatus = "cached";
  await render();
  expect(view.session.historySyncing).toBe(false);
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("keeps chat work through a null config query and forgets it on refusal", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  harness.botRef = bot(a);
  harness.environments = [environment("env")];
  harness.lists = { "env/main": ["task-1"] };
  await render();
  expect(view.session.keptWork?.list.rows).toHaveLength(1);
  harness.configMissing = true;
  await render();
  expect(view.session.keptWork?.list.rows).toHaveLength(1);
  harness.environments = [{ ...environment("env", false), refused: true }];
  await render();
  expect(view.session.keptWork).toBeNull();
  harness.environments = [environment("env", false)];
  await render();
  expect(view.session.keptWork).toBeNull();
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("keeps keptWork across offline -> connected while listBotThreads is pending, and drops on settled empty/failure", async () => {
  const a = EnvironmentId.make("env");
  harness.supportsTaskThreads = true;
  harness.botRef = bot(a);
  harness.environments = [environment("env", true)];
  harness.lists = { "env/main": ["task-1"] };
  await render();
  expect(view.session.keptWork?.list.rows).toHaveLength(1);

  // Drop offline: keptWork stays.
  harness.environments = [environment("env", false)];
  await render();
  expect(view.session.keptWork?.list.rows).toHaveLength(1);

  // Reconnect while listBotThreads is in-flight (no data yet, listPending=true): keptWork stays.
  harness.lists = {};
  harness.listPending = true;
  harness.environments = [environment("env", true)];
  await render();
  expect(view.session.keptWork?.list.rows).toHaveLength(1);

  // Settled failure/disabled (listPending=false, no data): keptWork drops to null.
  harness.listPending = false;
  await render();
  expect(view.session.keptWork).toBeNull();
  await botSessions.disposeMobileGoatBotEnvironment(a);
});

it("drops send authority immediately if a refusal arrives before transport teardown", async () => {
  const env = EnvironmentId.make("refused-while-live");
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  await render();
  expect(view.session.canSend).toBe(true);
  harness.environments = [{ ...environment(env), refused: true }];
  await render();
  expect(view.session.canSend).toBe(false);
  expect(view.session.canType).toBe(false);
  expect(view.session.refusedBy).toBe(env);
  expect(view.session.threadId).toBeNull();
  expect(view.session.sendThreadId).toBeNull();
  expect(view.session.onSend("must not queue")).toBe(false);
  await botSessions.disposeMobileGoatBotEnvironment(env);
});
