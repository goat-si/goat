// @vitest-environment jsdom
// Load the real session against the host fixture before the screen harness supplies its own session.
import { act, Profiler } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { bot, environment, harness, setupSession } from "./useMobileGoatBotSession.testHarness";
import { useMobileGoatBotSession as realSession } from "./useMobileGoatBotSession";
import { conversation } from "./useMobileGoatBotSession.fixtures";
import { models, render, setupComposer } from "./goatBotScreenTestHarness";
import { botChatOnScreen } from "../agent-awareness/botChatOnScreen";

const env = EnvironmentId.make("paired");
const chat = { key: "chat-1", name: "GoatBot" };
const sheet = { key: "settings", name: "ThreadSettingsSheet" };
const picker = { key: "model", name: "ThreadModelPicker" };
const granted = AsyncResult.success({ authenticated: true, permissions: ["orchestration:read", "orchestration:operate"] });
const liveChat = { deletedAt: null, lastVisitedAt: "2026-12-15T23:00:00Z" };
const visit = vi.fn();
const dispatch = vi.fn();
let stack = [chat];
let foreground = true;
let unread = false;
let rosterCurrent: boolean | undefined;
let session: ReturnType<typeof realSession>;

vi.doMock("@react-navigation/native", () => ({
  useIsFocused: () => stack.at(-1)?.key === chat.key,
  useRoute: () => chat,
  useNavigation: () => ({ dispatch, addListener: () => () => {}, canGoBack: () => true }),
  useNavigationState: (select: (value: unknown) => unknown) => select({ routes: stack, index: stack.length - 1 }),
  useFocusEffect: () => {},
  StackActions: { push: (name: string) => ({ name }) },
}));
const appState = await import("../../lib/appState");
vi.doMock("../../lib/appState", () => ({
  ...appState,
  useAppActive: () => foreground,
  useAppForeground: () => foreground,
}));
const keyboard = await import("react-native-keyboard-controller");
vi.doMock("react-native-keyboard-controller", () => ({
  ...keyboard,
  KeyboardController: { isVisible: () => false },
}));
const entities = await import("../../state/entities");
const config = { providers: [], settings: { providerInstances: {} } };
vi.doMock("../../state/entities", () => ({
  ...entities,
  useEnvironmentServerConfig: () => config,
}));
const atomReact = await import("@effect/atom-react");
vi.doMock("@effect/atom-react", async () => ({
  ...await vi.importActual<typeof atomReact>("@effect/atom-react"),
  ...atomReact,
}));
vi.doMock("./useMobileBotPreview", () => ({
  useMobileBotPreview: () => ({ unread, at: "2026-12-16T00:00:00Z" }),
}));
vi.doMock("./useMobileBotRoster", () => ({
  useMobileGoatBotMember: () => ({
    main: null, member: null, listedBots: [],
    directRoster: rosterCurrent === undefined ? undefined : { refreshing: false, isCurrent: () => rosterCurrent === true },
  }),
}));
vi.doMock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
// Mount the route's lazy approval slot without starting the native request runtime in jsdom.
vi.doMock("./MobileBotApprovals", () => ({
  default: () => <button data-bot-approval="">Approve</button>,
}));
vi.doMock("../../state/use-atom-command", () => ({ useAtomCommand: () => visit }));
vi.doMock("./useMobileGoatBotSession", () => ({
  useMobileGoatBotSession: (...args: Parameters<typeof realSession>) => {
    session = realSession(...args);
    return session;
  },
}));

const { GoatBotRouteScreen } = await import("./GoatBotRouteScreen");
const { ExistingThreadSettingsRouteProvider, useExistingThreadSettingsRouteSession, useExistingThreadSettingsRoutePresentation } =
  await import("../threads/existing-thread-settings-route");
const { useGoatBotPresentedSettingsOwner } = await import("./useGoatBotSettingsSheet");
const ownerCommit = vi.fn();

function SheetOwner() {
  return <output>{useGoatBotPresentedSettingsOwner()}</output>;
}

function SheetEdit() {
  const active = useExistingThreadSettingsRouteSession();
  const { present } = useExistingThreadSettingsRoutePresentation();
  return active ? (
    <button data-edit-prompt="" onClick={() => present({ ...active, prompt: "new prompt" })}>{active.prompt}</button>
  ) : null;
}

const tree = () => (
  <ExistingThreadSettingsRouteProvider>
    <GoatBotRouteScreen route={{ ...chat, params: {} }} />
    <Profiler id="owner" onRender={ownerCommit}><SheetOwner /></Profiler>
    <SheetEdit />
  </ExistingThreadSettingsRouteProvider>
);

let view: Awaited<ReturnType<typeof render>> | undefined;
beforeEach(() => {
  setupSession();
  setupComposer();
  stack = [chat];
  foreground = true;
  unread = false;
  rosterCurrent = undefined;
  dispatch.mockClear();
  visit.mockClear();
  harness.environments = [environment(env)];
  harness.botRef = bot(env);
  harness.sessionState = granted;
  harness.botShell = liveChat;
  harness.shellLive = true;
  harness.items = conversation({ environmentId: env, threadId: "worker-1" }).slice(0, 2);
  models.main = {
    environmentId: env, label: "Replay", accessibilityLabel: "Bot model", disabled: false,
    items: [], provider: null, select: vi.fn(), selectSelection: vi.fn(),
    selection: { instanceId: ProviderInstanceId.make("codex"), model: "test" },
  };
});
afterEach(async () => {
  await view?.unmount();
  view = undefined;
  models.main = null;
  vi.unstubAllGlobals();
});

async function openSettings() {
  view = await render(tree());
  expect(view.container.textContent).toContain("Check the disks");
  expect(session.canSend).toBe(true);
  expect(botChatOnScreen()).not.toBeNull();
  const send = session.onSend;
  const model = view.container.querySelector<HTMLButtonElement>('[aria-label="Bot model"]');
  expect(model).not.toBeNull();
  await act(async () => model?.click());
  expect(dispatch).toHaveBeenCalledWith({ name: "ThreadSettingsSheet" });
  expect(view.container.querySelector("output")?.textContent).toBeTruthy();
  visit.mockClear();
  return { mounted: view, send };
}

it("keeps the actual conversation under its model control without sending or marking new replies read", async () => {
  const { mounted, send } = await openSettings();
  await act(async () => { await vi.dynamicImportSettled(); });
  const approval = () => mounted.container.querySelector("[data-bot-approval]");
  expect(approval()).not.toBeNull();
  const messages = conversation({ environmentId: env, threadId: "worker-1" });
  const reply = messages[1];
  if (!reply || reply.item.type !== "assistant_message") throw new Error("Missing fixture reply");
  harness.items = [messages[0], { ...reply, item: { ...reply.item, text: "Checking the latest result." } }];
  for (const routes of [[chat, sheet], [chat, sheet, picker]]) {
    stack = routes;
    unread = true;
    await mounted.rerender(tree());
    expect(harness.itemReads.at(-1)).toBe("bot");
    expect(mounted.container.textContent).toContain("Check the disks");
    expect(mounted.container.textContent).toContain("Checking the latest result.");
    expect(session.canSend).toBe(false);
    expect(session.canType).toBe(false);
    expect(approval()).toBeNull();
    expect(send("old press")).toBe(false);
    expect(visit).not.toHaveBeenCalled();
    expect(botChatOnScreen()).toBeNull();
  }
  stack = [chat];
  await mounted.rerender(tree());
  expect(session.canSend).toBe(true);
  expect(approval()).not.toBeNull();
  expect(botChatOnScreen()).not.toBeNull();
  expect(visit).toHaveBeenCalledOnce();
});

it("receives live settings edits without notifying the owner-only reader on every keystroke", async () => {
  const { mounted } = await openSettings();
  const button = mounted.container.querySelector<HTMLButtonElement>("button[data-edit-prompt]");
  ownerCommit.mockClear();
  await act(async () => button?.click());
  expect(button?.textContent).toBe("new prompt");
  expect(ownerCommit).not.toHaveBeenCalled();
});

it("retires a chat first listed and then removed while its sheet is still open", async () => {
  harness.botShell = null;
  const { mounted, send } = await openSettings();
  stack = [chat, sheet];
  await mounted.rerender(tree());
  expect(mounted.container.textContent).toContain("Check the disks");
  harness.botShell = liveChat;
  await mounted.rerender(tree());
  expect(harness.itemReads.at(-1)).toBe("bot");
  harness.botShell = null;
  await mounted.rerender(tree());
  expect(harness.itemReads.at(-1)).toBeNull();
  expect(mounted.container.textContent).not.toContain("Check the disks");
  harness.botShell = liveChat;
  harness.items = [...harness.items];
  await mounted.rerender(tree());
  expect(harness.itemReads.at(-1)).toBeNull();
  expect(send("after removal")).toBe(false);
});

for (const reason of [
  "read grant", "history denial", "stale roster", "deleted chat", "missing chat",
  "new connection", "account change", "new screen", "stacked picker", "background",
]) {
  it(`discards the covered timeline on ${reason} even if a late response arrives`, async () => {
    if (reason === "stale roster") rosterCurrent = true;
    const { mounted, send } = await openSettings();
    stack = [chat, sheet];
    await mounted.rerender(tree());
    expect(mounted.container.textContent).toContain("Check the disks");
    if (reason === "read grant") harness.sessionState = AsyncResult.success({ authenticated: true, permissions: ["orchestration:operate"] });
    if (reason === "history denial") harness.historyError = { cause: { code: "permission_denied" } };
    if (reason === "stale roster") rosterCurrent = false;
    if (reason === "deleted chat") harness.botShell = { deletedAt: "2026-12-16T01:00:00Z" };
    if (reason === "missing chat") harness.botShell = null;
    if (reason === "new connection") harness.connection = AsyncResult.success({ phase: "connected", generation: 2 });
    if (reason === "account change") harness.account = "another";
    if (reason === "new screen") stack = [chat, { ...chat, key: "chat-2" }, sheet];
    if (reason === "stacked picker") stack = [chat, sheet, picker, { ...picker, key: "another" }];
    if (reason === "background") foreground = false;
    const expectReleased = async () => {
      await mounted.rerender(tree());
      expect(harness.itemReads.at(-1)).toBeNull();
      expect(mounted.container.textContent).not.toContain("Check the disks");
      expect(send("late press")).toBe(false);
      expect(botChatOnScreen()).toBeNull();
      expect(visit).not.toHaveBeenCalled();
    };
    await expectReleased();
    harness.items = [...harness.items];
    unread = true;
    harness.sessionState = granted;
    harness.historyError = null;
    if (reason === "stale roster") rosterCurrent = true;
    harness.botShell = liveChat;
    harness.connection = null;
    harness.account = null;
    stack = [chat, sheet];
    foreground = true;
    await expectReleased();
  });
}
