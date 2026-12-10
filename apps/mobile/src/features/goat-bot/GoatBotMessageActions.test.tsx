// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { GoatBotRow } from "@goat/client-runtime/goatBot";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

type Props = Record<string, unknown> & { children?: ReactNode };
type A11yNode = HTMLElement & {
  __a11y?: (event: { nativeEvent: { actionName: string } }) => void;
};
const native = vi.hoisted(() => ({
  platform: { OS: "ios" as "ios" | "android" },
  sheets: [] as Array<{ options: string[]; cancelButtonIndex?: number; pick: (index: number) => void }>,
  alerts: [] as Array<{
    title: string;
    buttons: Array<{ text: string; onPress?: () => void }>;
    options?: { cancelable?: boolean };
  }>,
  shares: [] as unknown[],
  announcements: [] as string[],
  opened: [] as string[],
}));
const shareFails = vi.hoisted(() => ({ value: false }));
vi.mock("react-native", async () => {
  const { createElement } = await import("react");
  // A click is a tap and a context menu a long press. As with React Native's responder, the
  // innermost element that handles a gesture takes it: a bubble never sees a press its link took.
  const element = (tag: string) => (props: Props) =>
    createElement(
      tag,
      {
        "aria-label": props.accessibilityLabel,
        role: props.accessibilityRole,
        "data-testid": props.testID,
        "data-actions": (props.accessibilityActions as Array<{ name: string; label?: string }> | undefined)
          ?.map((action) => action.label ?? action.name)
          .join(","),
        "data-accessible": props.accessible === undefined ? undefined : String(props.accessible),
        "data-selectable": props.selectable ? "true" : undefined,
        "data-size":
          typeof (props.style as { width?: unknown } | undefined)?.width === "number"
            ? String((props.style as { width: number }).width)
            : undefined,
        ref: (node: A11yNode | null) => {
          if (node) node.__a11y = props.onAccessibilityAction as A11yNode["__a11y"];
        },
        onClick: props.onPress
          ? (event: Event) => {
              event.stopPropagation();
              (props.onPress as () => void)();
            }
          : undefined,
        onContextMenu: props.onLongPress
          ? (event: Event) => {
              event.preventDefault();
              event.stopPropagation();
              (props.onLongPress as () => void)();
            }
          : undefined,
      },
      props.children,
    );
  return {
    Platform: native.platform,
    View: element("div"),
    Text: element("span"),
    Pressable: element("div"),
    ScrollView: element("div"),
    TextInput: (props: Props) =>
      createElement("textarea", {
        readOnly: props.editable === false,
        value: props.value,
        "aria-label": props.accessibilityLabel,
        "data-multiline": String(Boolean(props.multiline)),
        onChange: () => {},
      }),
    Modal: (props: Props) =>
      props.visible ? createElement("div", { role: "dialog" }, props.children) : null,
    ActionSheetIOS: {
      showActionSheetWithOptions: (
        options: { options: string[]; cancelButtonIndex?: number },
        pick: (index: number) => void,
      ) => native.sheets.push({ ...options, pick }),
    },
    Alert: {
      alert: (
        title: string,
        _message: string | undefined,
        buttons: Array<{ text: string; onPress?: () => void }>,
        options?: { cancelable?: boolean },
      ) => native.alerts.push({ title, buttons, ...(options ? { options } : {}) }),
    },
    Share: {
      share: async (content: unknown) => {
        if (shareFails.value) throw new Error("no share sheet");
        native.shares.push(content);
        return { action: "sharedAction" };
      },
    },
    AccessibilityInfo: {
      announceForAccessibility: (message: string) => native.announcements.push(message),
    },
    useWindowDimensions: () => ({ width: 393, height: 852 }),
    StyleSheet: { create: (value: unknown) => value },
  };
});
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string | { ios: string } }) => (
    <i data-symbol={typeof props.name === "string" ? props.name : props.name.ios} />
  ),
}));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("./GoatBotFace", () => ({ GoatBotProgressFace: () => null }));
vi.mock("./GoatBotShimmerText", () => ({ GoatBotShimmerText: () => null }));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));
// The rest of a row (memory link, pages, files, task cards, model caption) is other tests'.
vi.mock("../settings/SettingsMemoryRouteScreen", () => ({ MemoryReportLink: () => null }));
vi.mock("./GoatBotHtmlRender", () => ({ GoatBotHtmlRenderRow: () => null }));
vi.mock("./GoatBotModelDock", () => ({ GoatBotReplyExecutionCaption: () => null }));
vi.mock("./GoatBotProposalCard", () => ({ GoatBotProposalCard: () => null }));
vi.mock("./GoatBotReplyFiles", () => ({ GoatBotReplyFiles: () => null }));
vi.mock("./GoatBotTaskRow", () => ({ GoatBotTaskRow: () => null }));
vi.mock("./GoatBotUserAttachments", () => ({ GoatBotUserAttachments: () => null }));
// The native Markdown view draws its own selection and link menus; its source stands in for it.
vi.mock("./GoatBotMarkdown", () => ({
  GoatBotMarkdown: (props: { text: string }) => <span data-testid="markdown">{props.text}</span>,
}));
vi.mock("./goatBotHaptics", () => ({ triggerGoatBotSelectionHaptic: () => {} }));
vi.mock("../../lib/openExternalUrl", () => ({
  tryOpenExternalUrl: async (url: string) => {
    native.opened.push(url);
    return true;
  },
}));
const clipboard = vi.hoisted(() => ({
  copy: vi.fn(async (_text: string, _options?: unknown) => true),
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: clipboard.copy }));

import { GoatBotTimelineRow } from "./GoatBotTimelineRow";

const at = "2026-12-10T01:02:00Z";
const bot = (
  text: string,
  overrides: Partial<Extract<GoatBotRow, { kind: "bot" }>> = {},
): GoatBotRow => ({
  kind: "bot",
  id: "bot",
  text,
  createdAt: at,
  tone: "reply",
  proactive: false,
  replyTo: null,
  options: [],
  firstInGroup: true,
  groupPosition: "single",
  ...overrides,
});
const person = (text: string): GoatBotRow => ({
  kind: "user",
  id: "user",
  sendKey: null,
  requestKey: null,
  text,
  createdAt: at,
  delivery: { state: "sent" },
  firstInGroup: true,
  groupPosition: "single",
  showReceipt: false,
});

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot> | null = null;
const onSend = vi.fn((_answer: string) => true);
beforeEach(() => {
  native.platform.OS = "ios";
  native.sheets.length = 0;
  native.alerts.length = 0;
  native.shares.length = 0;
  native.announcements.length = 0;
  native.opened.length = 0;
  shareFails.value = false;
  clipboard.copy.mockClear();
  clipboard.copy.mockImplementation(async () => true);
  onSend.mockClear();
});
afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  container?.remove();
});

async function show(row: GoatBotRow, extra: { streaming?: boolean } = {}) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(
      <GoatBotTimelineRow
        row={row}
        canSend
        onSend={onSend}
        onRetry={() => {}}
        onSelectThread={() => {}}
        {...extra}
      />,
    );
  });
}
const message = () => container.querySelector<A11yNode>('[data-testid="goat-bot-message"]');
const copyButton = () =>
  container.querySelector<A11yNode>('[aria-label="Copy message"], [aria-label="Copied"]');
async function longPress(node: Element | null) {
  expect(node).not.toBeNull();
  await act(async () => {
    node?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
  });
}
async function tap(node: Element | null) {
  expect(node).not.toBeNull();
  await act(async () => {
    node?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
}
async function pick(index: number) {
  await act(async () => native.sheets.at(-1)?.pick(index));
}
async function screenReader(node: A11yNode | null, actionName: string) {
  expect(node?.__a11y).toBeTypeOf("function");
  await act(async () => node?.__a11y?.({ nativeEvent: { actionName } }));
}
const byText = (text: string) =>
  [...container.querySelectorAll<HTMLElement>("div, span")].find(
    (node) => node.textContent === text && node.getAttribute("role") === "button",
  ) ?? null;

it("a long press on a bot reply offers Copy, Select text and Share, and Copy takes the whole reply", async () => {
  await show(bot("Ship it today.\nThen tell me."));
  await longPress(message());
  expect(native.sheets).toHaveLength(1);
  expect(native.sheets[0]?.options).toEqual(["Copy", "Select text", "Share", "Cancel"]);
  expect(native.sheets[0]?.cancelButtonIndex).toBe(3);
  await pick(0);
  expect(clipboard.copy).toHaveBeenCalledWith("Ship it today.\nThen tell me.", { target: "message" });
  expect(native.announcements).toContain("Message copied");
  // The bubble's long press is the menu's: the words no longer start a native selection under it.
  expect(container.querySelector('[data-selectable="true"]')).toBeNull();
  await pick(3);
  expect(clipboard.copy).toHaveBeenCalledTimes(1);
});

it("on Android the same choices come in a dialog that a tap outside dismisses, and Share shares the reply", async () => {
  native.platform.OS = "android";
  await show(bot("Ship it today."));
  await longPress(message());
  expect(native.sheets).toHaveLength(0);
  const dialog = native.alerts[0];
  expect(dialog?.buttons.map((button) => button.text)).toEqual(["Copy", "Select text", "Share"]);
  expect(dialog?.options?.cancelable).toBe(true);
  await act(async () => dialog?.buttons.find((button) => button.text === "Share")?.onPress?.());
  expect(native.shares).toEqual([{ message: "Ship it today." }]);
});

it("a long press on the person's own message copies it, and screen readers get the same three actions", async () => {
  await show(person("hello there"));
  const pill = message();
  expect(pill?.getAttribute("aria-label")).toMatch(/^You, .+: hello there$/);
  expect(pill?.getAttribute("data-accessible")).toBe("true");
  expect(pill?.getAttribute("data-actions")).toBe("Copy,Select text,Share");
  await longPress(pill);
  await pick(0);
  expect(clipboard.copy).toHaveBeenLastCalledWith("hello there", { target: "message" });
  await screenReader(pill, "share");
  expect(native.shares).toEqual([{ message: "hello there" }]);
  // The person's message has no Copy button; the bot's replies carry one.
  expect(copyButton()).toBeNull();
});

it("Select text opens the whole message in a sheet where part of it can be selected, and Done closes it", async () => {
  const words = "First line of the plan.\nSecond line with the command.";
  await show(bot(words));
  await longPress(message());
  await pick(1);
  const sheet = container.querySelector('[role="dialog"]');
  expect(sheet).not.toBeNull();
  // iOS selects a range only in a read-only text view; a selectable Text copies all or nothing there.
  const field = sheet?.querySelector("textarea");
  expect(field?.readOnly).toBe(true);
  expect(field?.value).toBe(words);
  await tap(byText("Done"));
  expect(container.querySelector('[role="dialog"]')).toBeNull();

  await act(async () => root?.unmount());
  native.platform.OS = "android";
  await show(bot(words));
  await longPress(message());
  await act(async () =>
    native.alerts.at(-1)?.buttons.find((button) => button.text === "Select text")?.onPress?.(),
  );
  const selectable = container.querySelector('[role="dialog"] [data-selectable="true"]');
  expect(selectable?.textContent).toBe(words);
});

it("a link inside a reply keeps its own tap and long press", async () => {
  const url = "https://example.com/plan";
  await show(bot("See " + url + " before we ship."));
  const link = container.querySelector('[role="link"]');
  await tap(link);
  expect(native.opened).toEqual([url]);
  await longPress(link);
  expect(native.alerts.map((alert) => alert.title)).toEqual([url]);
  expect(native.alerts[0]?.buttons.map((button) => button.text)).toEqual([
    "Cancel",
    "Copy link",
    "Open link",
  ]);
  expect(native.sheets).toHaveLength(0);
  // The rest of the bubble still opens the message menu.
  await longPress(message());
  expect(native.sheets).toHaveLength(1);
});

it("every bot reply has a quiet one-tap Copy beside its time; a Markdown reply keeps its native long press", async () => {
  const words = "**Done.** The fix is in.";
  await show(bot(words));
  // The native Markdown view selects text and opens link menus on its own long press.
  expect(container.querySelector('[data-testid="markdown"]')?.textContent).toBe(words);
  expect(message()).toBeNull();
  const button = copyButton();
  expect(button?.getAttribute("role")).toBe("button");
  expect(button?.querySelector("[data-symbol]")?.getAttribute("data-symbol")).toBe("doc.on.doc");
  expect(button?.parentElement?.textContent).toMatch(/\d/);
  await tap(button);
  expect(clipboard.copy).toHaveBeenCalledWith(words, { target: "message" });
  expect(native.announcements).toEqual(["Message copied"]);
  expect(copyButton()?.getAttribute("aria-label")).toBe("Copied");
  expect(copyButton()?.querySelector("[data-symbol]")?.getAttribute("data-symbol")).toBe("checkmark");
  // Its long press and its screen reader actions reach the rest of the menu.
  expect(copyButton()?.getAttribute("data-actions")).toBe("activate,Select text,Share");
  await longPress(copyButton());
  expect(native.sheets[0]?.options).toEqual(["Copy", "Select text", "Share", "Cancel"]);
  await screenReader(copyButton(), "share");
  expect(native.shares).toEqual([{ message: words }]);
});

it("says so when the clipboard refuses, and shows no check", async () => {
  clipboard.copy.mockImplementation(async () => false);
  await show(bot("Ship it today."));
  await tap(copyButton());
  expect(native.announcements).toEqual(["Couldn't copy the message"]);
  expect(copyButton()?.getAttribute("aria-label")).toBe("Copy message");
});

it("shows no Copy button while a reply is still arriving or when it has no words", async () => {
  await show(bot("Half a rep"), { streaming: true });
  expect(copyButton()).toBeNull();
  await act(async () => root?.unmount());
  await show(bot("   "));
  expect(copyButton()).toBeNull();
});

it("a question's words take the long press, and its choices still pick", async () => {
  await show(bot("Ship it now?", { options: ["Yes", "No"] }));
  await tap(container.querySelector('[aria-label="A. Yes"]'));
  expect(onSend).toHaveBeenCalledWith("Yes", undefined, undefined);
  expect(native.sheets).toHaveLength(0);
  await longPress(message());
  await pick(0);
  expect(clipboard.copy).toHaveBeenLastCalledWith("Ship it now?", { target: "message" });
});


it("in a reply split around a table, each plain prose card keeps the long press, and the table keeps its own Copy table", async () => {
  const words = ["Here are the numbers.", "", "| Day | Runs |", "| --- | --- |", "| Mon | 3 |", "", "That is all for today."].join("\n");
  await show(bot(words));
  const cards = [...container.querySelectorAll<A11yNode>('[data-testid="goat-bot-message"]')];
  expect(cards.map((card) => card.textContent)).toEqual(["Here are the numbers.", "That is all for today."]);
  expect(container.querySelector('[aria-label="Copy table"]')).not.toBeNull();
  await longPress(cards[1] ?? null);
  await pick(0);
  expect(clipboard.copy).toHaveBeenLastCalledWith("That is all for today.", { target: "message" });
});

it("a message that holds files keeps them separate for screen readers and gives its words the actions", async () => {
  await show({ ...person("see attached"), attachments: [{ id: "f1", type: "file", name: "notes.txt" }] } as GoatBotRow);
  const surfaces = [...container.querySelectorAll<A11yNode>('[data-testid="goat-bot-message"]')];
  const words = surfaces.find((node) => node.getAttribute("data-accessible") === "true");
  expect(words?.getAttribute("aria-label")).toMatch(/^You, .+: see attached$/);
  expect(words?.textContent).toBe("see attached");
  expect(words?.getAttribute("data-actions")).toBe("Copy,Select text,Share");
  await screenReader(words ?? null, "copy");
  expect(clipboard.copy).toHaveBeenLastCalledWith("see attached", { target: "message" });
});

it("shows a visible error when copying or sharing fails", async () => {
  clipboard.copy.mockImplementation(async () => false);
  await show(bot("Ship it today."));
  await longPress(message());
  await pick(0);
  expect(native.alerts.map((alert) => alert.title)).toEqual(["Could not copy"]);
  shareFails.value = true;
  await longPress(message());
  await pick(2);
  await act(async () => {});
  expect(native.alerts.map((alert) => alert.title)).toEqual(["Could not copy", "Could not share"]);
});

it("gives the Copy button a real 44pt target, 48dp on Android", async () => {
  await show(bot("Ship it today."));
  expect(copyButton()?.getAttribute("data-size")).toBe("44");
  await act(async () => root?.unmount());
  native.platform.OS = "android";
  await show(bot("Ship it today."));
  expect(copyButton()?.getAttribute("data-size")).toBe("48");
});
