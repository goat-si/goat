import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { BotId, EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

// Bot chat tabs on mobile (#4246): open tab strip appears only when 2+ chats are open;
// `+` New chat and `↺` Reopen closed chat live in the top header bar.
type Props = Record<string, unknown> & { children?: ReactNode };
const alerts = vi.hoisted(() => ({ calls: [] as Array<{ title: string; buttons?: Array<{ text: string; onPress?: () => void }> }> }));
vi.mock("react-native", () => ({
  View: (props: Props & { testID?: string }) => <div data-testid={props.testID}>{props.children}</div>,
  ScrollView: (props: Props) => <div>{props.children}</div>,
  Text: (props: Props) => <span>{props.children}</span>,
  Pressable: (props: Props & { testID?: string; onPress?: () => void; onLongPress?: () => void; accessibilityLabel?: string; accessibilityState?: { selected?: boolean }; disabled?: boolean }) => (
    <button
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      aria-selected={props.accessibilityState?.selected}
      disabled={props.disabled}
      onClick={props.onPress}
      onContextMenu={props.onLongPress}
    >
      {props.children}
    </button>
  ),
  Alert: { alert: (title: string, _message?: string, buttons?: Array<{ text: string; onPress?: () => void }>) => alerts.calls.push({ title, ...(buttons ? { buttons } : {}) }) },
}));
const host = vi.hoisted(() => ({ run: vi.fn(), capable: true, titles: {} as Record<string, string> }));
vi.mock("@goat2/client-runtime/environment", () => ({ scopeThreadRef: (environmentId: string, threadId: string) => ({ environmentId, threadId }) }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: Props & { maxFontSizeMultiplier?: number }) => (
    <span data-app-text="" data-max-scale={props.maxFontSizeMultiplier}>{props.children}</span>
  ),
}));
vi.mock("../../state/entities", () => ({
  useThreadShell: (ref: { threadId: string }) => (host.titles[ref.threadId] ? { title: host.titles[ref.threadId] } : null),
}));

import {
  MobileBotChatSwitcher,
  resetMobileBotChatsForTest,
  useMobileBotChatTabs,
  type MobileBotChatTabs,
} from "./MobileBotChatSwitcher";

type Bot = Parameters<typeof useMobileBotChatTabs>[0] & object;
const env = EnvironmentId.make("env");
const base: Bot = { botId: BotId.make("research"), environmentId: env, sessionThreadId: ThreadId.make("t-s"), name: "Research" };
const seen = { chat: undefined as ThreadId | null | undefined, tabs: null as MobileBotChatTabs | null };
function Screen({ bot }: { bot: Bot }) {
  const tabs = useMobileBotChatTabs(bot, () => host.run);
  seen.chat = tabs?.chatThreadId;
  seen.tabs = tabs;
  return tabs ? <MobileBotChatSwitcher bot={bot} tabs={tabs} hostSupports={host.capable} /> : null;
}
let root: Root | null = null;
let container: HTMLDivElement;
async function show(bot: Bot) {
  await act(async () => {
    root!.render(<Screen bot={bot} />);
  });
}
const q = (id: string) => container.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`);

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetMobileBotChatsForTest();
  host.run.mockReset();
  host.capable = true;
  host.titles = {};
  alerts.calls.length = 0;
  seen.tabs = null;
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it("stays hidden on a host without chat tabs and on single-chat bots so the top area stays one line", async () => {
  host.capable = false;
  await show(base);
  expect(q("goat-bot-chats")).toBeNull();
  expect(seen.chat).toBeNull();

  host.capable = true;
  await show(base);
  expect(q("goat-bot-chats")).toBeNull();
  expect(q("goat-bot-chat-new")).toBeNull();
  expect(seen.chat).toBeNull();
});

it("opens a chat tab through channel.botChatTab, switches to it, and shows the tab strip once 2+ chats are open", async () => {
  await show(base);
  host.run.mockResolvedValue({ threadId: "t-1" });
  await act(async () => {
    seen.tabs!.open();
  });
  expect(host.run).toHaveBeenCalledWith(base, { op: "open" });
  await show({ ...base, chatTabs: [{ threadId: ThreadId.make("t-1") }] });
  expect(seen.chat).toBe("t-1");
  expect(q("goat-bot-chats")).not.toBeNull();
  expect(q("goat-bot-chat-t-1")!.getAttribute("aria-selected")).toBe("true");
  // Header owns `+` and `↺`, so the tab strip renders only chat chips.
  expect(q("goat-bot-chat-new")).toBeNull();
  expect(q("goat-bot-chat-reopen")).toBeNull();
});

it("draws chip titles as app text that stops growing at the chrome font limit", async () => {
  await show({ ...base, chatTabs: [{ threadId: ThreadId.make("t-1") }] });
  for (const id of ["goat-bot-chat-t-s", "goat-bot-chat-t-1"]) {
    const label = q(id)!.querySelector("span");
    expect(label?.hasAttribute("data-app-text")).toBe(true);
    expect(label?.getAttribute("data-max-scale")).toBe("1.4");
  }
});

it("switches between chats, closes a tab after confirming, hides the strip again, and reopens the last closed one", async () => {
  host.titles = { "t-1": "Release notes" };
  const bot: Bot = { ...base, chatTabs: [{ threadId: ThreadId.make("t-1") }] };
  await show(bot);
  expect(q("goat-bot-chat-t-1")!.textContent).toBe("Release notes");
  expect(q("goat-bot-chat-t-s")!.textContent).toBe("Research");
  await act(async () => q("goat-bot-chat-t-1")!.click());
  expect(seen.chat).toBe("t-1");
  await act(async () => q("goat-bot-chat-t-s")!.click());
  expect(seen.chat).toBeNull();
  await act(async () => q("goat-bot-chat-t-1")!.click());

  // The first chat cannot be closed.
  q("goat-bot-chat-t-s")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
  expect(alerts.calls).toHaveLength(0);
  host.run.mockResolvedValue({ threadId: "t-1" });
  await act(async () => {
    q("goat-bot-chat-t-1")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
  });
  const confirm = alerts.calls.at(-1)!.buttons!.find((b) => b.text === "Close chat")!;
  await act(async () => confirm.onPress!());
  expect(host.run.mock.calls.at(-1)![1]).toEqual({ op: "close", threadId: "t-1" });
  await show({ ...base, chatTabs: [{ threadId: ThreadId.make("t-1"), closedAt: "2026-12-08T00:00:00.000Z" }] });
  expect(seen.chat).toBeNull();
  expect(seen.tabs?.canReopen).toBe(true);
  expect(q("goat-bot-chats")).toBeNull();

  await act(async () => {
    seen.tabs!.reopen();
  });
  expect(host.run.mock.calls.at(-1)![1]).toEqual({ op: "reopen" });
  await show({ ...base, chatTabs: [{ threadId: ThreadId.make("t-1") }] });
  expect(seen.chat).toBe("t-1");
});

it("says why when the host refuses a chat action", async () => {
  await show(base);
  host.run.mockResolvedValue({ error: "This bot is archived." });
  await act(async () => {
    seen.tabs!.open();
  });
  expect(alerts.calls.at(-1)?.title).toBe("Chats");
  expect(seen.chat).toBeNull();
});

it("ignores a late open across a host switch, even with matching bot and chat ids", async () => {
  const tab = ThreadId.make("shared");
  const a = { ...base, chatTabs: [{ threadId: tab }] };
  const b = { ...a, environmentId: EnvironmentId.make("other") };
  await show(a);
  const result = Promise.withResolvers<{ threadId: ThreadId }>();
  host.run.mockReturnValueOnce(result.promise);
  await act(async () => seen.tabs!.open());
  await show(b);
  await act(async () => result.resolve({ threadId: tab }));
  expect(seen.chat).toBeNull();
  await show(a);
  expect(seen.chat).toBeNull();
  await act(async () => seen.tabs!.select(tab));
  await show(b);
  expect(seen.chat).toBeNull();
  await show(a);
  expect(seen.chat).toBe(tab);
});

it("keeps a newer selection when an open completes late on the same host", async () => {
  const one = ThreadId.make("one");
  const two = ThreadId.make("two");
  await show({ ...base, chatTabs: [{ threadId: one }, { threadId: two }] });
  const result = Promise.withResolvers<{ threadId: ThreadId }>();
  host.run.mockReturnValueOnce(result.promise);
  await act(async () => seen.tabs!.open());
  await act(async () => seen.tabs!.select(one));
  await act(async () => result.resolve({ threadId: two }));
  expect(seen.chat).toBe(one);
  expect(seen.tabs?.busy).toBe(false);
});

it("updates a stable profile immediately and scopes the selected tab to its session", async () => {
  const tab = ThreadId.make("shared");
  const original = { ...base, chatTabs: [{ threadId: tab }] };
  const replacement = { ...original, sessionThreadId: ThreadId.make("new-session") };
  await show(original);
  await act(async () => seen.tabs!.select(tab));
  expect(q("goat-bot-chat-shared")!.getAttribute("aria-selected")).toBe("true");
  await show(replacement);
  expect(seen.chat).toBeNull();
  await act(async () => seen.tabs!.select(tab));
  await show(original);
  expect(seen.chat).toBe(tab);
  await act(async () => seen.tabs!.select(original.sessionThreadId));
  expect(seen.chat).toBeNull();
  await show(replacement);
  expect(seen.chat).toBe(tab);
});
