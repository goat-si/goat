// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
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
  menus: [] as Array<{
    actions: ReadonlyArray<{ id: string; title: string; image?: string }>;
    longPress: boolean;
    press: (id: string) => void;
  }>,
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
vi.mock("../settings/SettingsMemoryEntryPoints", () => ({ MemoryReportLink: () => null }));
vi.mock("./GoatBotHtmlRender", () => ({ GoatBotHtmlRenderRow: () => null }));
vi.mock("./GoatBotModelDock", () => ({ GoatBotReplyExecutionCaption: () => null }));
vi.mock("./GoatBotProposalCard", () => ({ GoatBotProposalCard: () => null }));
vi.mock("./GoatBotReplyFiles", () => ({ GoatBotReplyFiles: () => null }));
vi.mock("./GoatBotTaskRow", () => ({ GoatBotTaskRow: () => null }));
vi.mock("./GoatBotUserAttachments", () => ({ GoatBotUserAttachments: () => null }));
// A streaming reply's live text comes from the thread store; these rows are finished.
vi.mock("./useGoatBotReplyText", () => ({ useGoatBotReplyText: () => null }));
// The native Markdown view draws its own selection and link menus; its source stands in for it.
vi.mock("./GoatBotMarkdown", () => ({
  GoatBotMarkdown: (props: { text: string; selectable?: boolean }) => (
    <span data-testid="markdown" data-native-selection={String(props.selectable ?? true)}>
      {props.text}
    </span>
  ),
}));
vi.mock("./goatBotHaptics", () => ({ triggerGoatBotSelectionHaptic: () => {} }));
// The platform menu (a lifted bubble with UIContextMenu on iOS, the anchored menu on Android) opens
// on a long press that no inner link or button took; it records what it offers.
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    actions: ReadonlyArray<{ id: string; title: string; image?: string }>;
    shouldOpenOnLongPress?: boolean;
    onPressAction?: (event: { nativeEvent: { event: string } }) => void;
    children?: ReactNode;
  }) => (
    <div
      data-testid="message-menu"
      onContextMenu={(event) => {
        event.preventDefault();
        if (!props.shouldOpenOnLongPress) return;
        native.menus.push({
          actions: props.actions,
          longPress: true,
          press: (id) => props.onPressAction?.({ nativeEvent: { event: id } }),
        });
      }}
    >
      {props.children}
    </div>
  ),
}));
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
  native.menus.length = 0;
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
// Anything that would be an inline Copy under or beside a message.
const inlineCopy = () =>
  container.querySelector(
    '[aria-label="Copy message"], [aria-label="Copied"], [data-symbol="doc.on.doc"], [data-symbol="checkmark"]',
  );
const MESSAGE_MENU = [
  { id: "copy", title: "Copy", image: "doc.on.doc" },
  { id: "select", title: "Select text", image: "character.cursor.ibeam" },
  { id: "share", title: "Share", image: "square.and.arrow.up" },
];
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
async function pick(id: string) {
  await act(async () => native.menus.at(-1)?.press(id));
}
async function screenReader(node: A11yNode | null, actionName: string) {
  expect(node?.__a11y).toBeTypeOf("function");
  await act(async () => node?.__a11y?.({ nativeEvent: { actionName } }));
}
const byText = (text: string) =>
  [...container.querySelectorAll<HTMLElement>("div, span")].find(
    (node) => node.textContent === text && node.getAttribute("role") === "button",
  ) ?? null;

it("a long press on a bot reply opens the native menu with Copy, Select text and Share, and Copy takes the whole reply", async () => {
  await show(bot("Ship it today.\nThen tell me."));
  await longPress(message());
  expect(native.menus).toHaveLength(1);
  expect(native.menus[0]?.actions).toEqual(MESSAGE_MENU);
  // The platform menu, never an action sheet or a dialog.
  expect(native.sheets).toHaveLength(0);
  expect(native.alerts).toHaveLength(0);
  await pick("copy");
  expect(clipboard.copy).toHaveBeenCalledWith("Ship it today.\nThen tell me.", { target: "message" });
  expect(native.announcements).toContain("Message copied");
  // The bubble's long press is the menu's: the words no longer start a native selection under it.
  expect(container.querySelector('[data-selectable="true"]')).toBeNull();
});

it("no message shows an inline Copy: not a finished reply, a streaming one, a group, nor the person's", async () => {
  await show(bot("Ship it today."));
  expect(inlineCopy()).toBeNull();
  // The time is all that sits under a reply.
  expect(message()?.parentElement?.parentElement?.textContent).toMatch(/\d/);
  for (const [row, streaming] of [
    [bot("Half a rep"), true],
    [bot("First of two", { groupPosition: "first" }), false],
    [bot("**Done.** The fix is in."), false],
    [person("hello there"), false],
  ] as const) {
    await act(async () => root?.unmount());
    await show(row, { streaming });
    expect(inlineCopy()).toBeNull();
  }
});

it("on Android the same menu opens on a long press, and Share shares the reply", async () => {
  native.platform.OS = "android";
  await show(bot("Ship it today."));
  await longPress(message());
  expect(native.alerts).toHaveLength(0);
  expect(native.menus[0]?.actions.map((action) => action.title)).toEqual(["Copy", "Select text", "Share"]);
  await pick("share");
  expect(native.shares).toEqual([{ message: "Ship it today." }]);
});

it("a long press anywhere on a Markdown reply opens the same menu, and its words leave the native selection to Select text", async () => {
  const words = "**Done.** The fix is in.";
  await show(bot(words));
  const markdown = container.querySelector('[data-testid="markdown"]');
  expect(markdown?.textContent).toBe(words);
  expect(markdown?.getAttribute("data-native-selection")).toBe("false");
  await longPress(markdown);
  expect(native.menus).toHaveLength(1);
  expect(native.menus[0]?.actions).toEqual(MESSAGE_MENU);
  await pick("copy");
  expect(clipboard.copy).toHaveBeenCalledWith(words, { target: "message" });
  await pick("select");
  expect(container.querySelector('[role="dialog"] textarea')?.getAttribute("readonly")).not.toBeNull();
});

it("a long press on the person's own message opens the menu, and screen readers get the same three actions", async () => {
  await show(person("hello there"));
  const pill = message();
  expect(pill?.getAttribute("aria-label")).toMatch(/^You, .+: hello there$/);
  expect(pill?.getAttribute("data-accessible")).toBe("true");
  expect(pill?.getAttribute("data-actions")).toBe("Copy,Select text,Share");
  await longPress(pill);
  expect(native.menus[0]?.actions).toEqual(MESSAGE_MENU);
  await pick("copy");
  expect(clipboard.copy).toHaveBeenLastCalledWith("hello there", { target: "message" });
  await screenReader(pill, "share");
  expect(native.shares).toEqual([{ message: "hello there" }]);
});

it("Select text opens the whole message in a sheet where part of it can be selected, and Done closes it", async () => {
  const words = "First line of the plan.\nSecond line with the command.";
  await show(bot(words));
  await longPress(message());
  await pick("select");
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
  await pick("select");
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
  expect(native.menus).toHaveLength(0);
  // The rest of the bubble still opens the message menu.
  await longPress(message());
  expect(native.menus).toHaveLength(1);
});

it("says so when the clipboard refuses", async () => {
  clipboard.copy.mockImplementation(async () => false);
  await show(bot("Ship it today."));
  await longPress(message());
  await pick("copy");
  expect(native.announcements).toEqual(["Couldn't copy the message"]);
});

it("a question's words take the long press, and its choices still pick", async () => {
  await show(bot("Ship it now?", { options: ["Yes", "No"] }));
  await tap(container.querySelector('[aria-label="A. Yes"]'));
  expect(onSend).toHaveBeenCalledWith("Yes", undefined, undefined);
  expect(native.menus).toHaveLength(0);
  await longPress(message());
  await pick("copy");
  expect(clipboard.copy).toHaveBeenLastCalledWith("Ship it now?", { target: "message" });
});

it("in a reply split around a table, each prose card keeps the long press, and the table keeps its own Copy table", async () => {
  const words = ["Here are the numbers.", "", "| Day | Runs |", "| --- | --- |", "| Mon | 3 |", "", "That is all for today."].join("\n");
  await show(bot(words));
  const cards = [...container.querySelectorAll<A11yNode>('[data-testid="goat-bot-message"]')];
  expect(cards.map((card) => card.textContent)).toEqual(["Here are the numbers.", "That is all for today."]);
  expect(container.querySelector('[aria-label="Copy table"]')).not.toBeNull();
  // The table card has no message menu, so its words keep the native selection; the prose cards don't.
  expect(
    [...container.querySelectorAll('[data-testid="markdown"]')].map((node) => node.getAttribute("data-native-selection")),
  ).toEqual(["true"]);
  await longPress(cards[1] ?? null);
  await pick("copy");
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
  await pick("copy");
  expect(native.alerts.map((alert) => alert.title)).toEqual(["Could not copy"]);
  shareFails.value = true;
  await longPress(message());
  await pick("share");
  await act(async () => {});
  expect(native.alerts.map((alert) => alert.title)).toEqual(["Could not copy", "Could not share"]);
});

it("exposes an explicit Copy button on wide live-visual bot bubbles so Copy stays accessible", async () => {
  const words = ["Here is the chart:", "", "```live-html", "<div>98%</div>", "```"].join("\n");
  await show(bot(words));
  const copyButton = container.querySelector('[data-testid="goat-bot-wide-copy-button"]');
  expect(copyButton).not.toBeNull();
  expect(copyButton?.getAttribute("aria-label")).toBe("Copy");
  await tap(copyButton);
  expect(clipboard.copy).toHaveBeenLastCalledWith(words, { target: "message" });
});
