import { act } from "react";
import {
  buildGoatBotTimeline,
  type GoatBotMessagePresentation,
  type GoatBotPendingInput,
  type GoatBotRow,
  type GoatBotTaskCard,
} from "@goat2/client-runtime/goatBot";
import { EnvironmentId, MessageId, type OrchestrationV2TurnItem, ThreadId, TurnItemId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import type { Atom } from "effect/reactivity";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  createNativeMemoryHarness,
  renderNative,
  type NativeMemoryHarness,
} from "../../testing/memoryNativeHarness";

const appearance = vi.hoisted(() => ({ mode: "light" as "light" | "dark", baseFontSize: 16 }));
// The box's $ / @ / / suggestions read live machine state; this screen test does not need them.
vi.mock("./useGoatBotTriggerSources", () => ({ useGoatBotTriggerSources: () => null }));
vi.mock("../../lib/protectedData", () => ({ whenProtectedDataAvailable: async () => {} }));
vi.mock("expo-secure-store", () => ({ getItemAsync: async () => null, setItemAsync: async () => {} }));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));

// Event lines resolve their routine or task against the home's reads, which this test does not load.
// Chat file cards read the Library through the environment runtime; GoatBotTimelineRow.files.test covers them.
// Editing a member from its chat reads secure storage and bot permissions; these tests do not.
// S5c-C2: the bot model policy dock reads the session's goat2 methods; GoatBotScreen.modelDock.test covers it.
vi.mock("./useGoatBotScreenModelPolicy", () => ({ useGoatBotScreenModelPolicy: () => ({ dock: null, holdsDraft: false, replacesBanner: false, captions: new Map(), locale: "en" }) }));
vi.mock("./MobileNewBotNameRow", () => ({
  useMobileBotEditing: () => ({ nameRow: null, editSheet: null, openEdit: undefined }),
}));
vi.mock("./GoatBotReplyFiles", () => ({
  GoatBotFilesProvider: (props: { children?: unknown }) => props.children,
  GoatBotReplyFiles: () => null,
}));
vi.mock("./useGoatBotEventTargets", () => ({
  useGoatBotEventTargets: () => ({ land: () => null, key: "" }),
}));
vi.mock("@legendapp/list/react-native", () => ({ LegendList: () => null }));
vi.mock("./MobileBotWork", () => ({ MobileBotWork: () => null }));
vi.mock("./GoatBotFace", async () => {
  const { Text } = await import("react-native");
  return {
    GoatBotHeaderFace: () => null,
    GoatBotProgressFace: (props: { state: string; inView: boolean }) => (
      <Text>{`face:${props.state}:${props.inView}|`}</Text>
    ),
  };
});
vi.mock("./GoatBotShimmerText", async () => {
  const { Text } = await import("react-native");
  return {
    GoatBotShimmerText: (props: { label: string; animate: boolean }) => (
      <Text>{`shimmer:${props.label}:${props.animate}`}</Text>
    ),
  };
});
// The native Markdown renderer cannot load under Vitest; its source text stands in for it.
const markdown = vi.hoisted(() => ({ onVisualFollowUp: undefined as ((prompt: string) => void) | undefined }));
vi.mock("./GoatBotMarkdown", async () => {
  const { Text } = await import("react-native");
  return {
    GoatBotMarkdown: (props: { text: string; onVisualFollowUp?: (prompt: string) => void }) => {
      markdown.onVisualFollowUp = props.onVisualFollowUp;
      return <Text>{`md[${props.text}]`}</Text>;
    },
  };
});
vi.mock("./GoatBotComposerAttachments", () => ({
  GoatBotAttachButton: () => null,
  goatBotAttachmentPaste: () => async () => {},
  GoatBotAttachmentStrip: () => null,
  releaseGoatBotAttachments: () => {},
}));
vi.mock("@react-navigation/elements", async () => ({
  HeaderHeightContext: (await import("react")).createContext<number | undefined>(undefined),
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: (props: { children?: unknown }) => props.children },
  useAnimatedStyle: (style: () => object) => style(),
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: () => null,
  useReanimatedKeyboardAnimation: () => ({ progress: { value: 0 } }),
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollView: () => null }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("./useMobileGoatBotHomeSettings", () => ({
  useMobileGoatBotHomeSettings: () => ({ moveTarget: null, error: null }),
}));
// The chat's step reader and file opener load the environment runtime. A streaming reply's live
// text is one atom per (source thread, item), as the thread store keeps it.
const liveText = vi.hoisted(() => ({ atoms: new Map<string, unknown>() }));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentThreadDetails: {
      assistantMessageTextAtom: (
        ref: { environmentId: string; threadId: string },
        sourceThreadId: string,
        itemId: string,
      ) => {
        const key = `${ref.environmentId}/${ref.threadId}/${sourceThreadId}/${itemId}`;
        let atom = liveText.atoms.get(key);
        if (atom === undefined) {
          atom = Atom.make<string | null>(null).pipe(Atom.keepAlive);
          liveText.atoms.set(key, atom);
        }
        return atom;
      },
    },
  };
});
vi.mock("./openBotLibraryFile", () => ({ openBotLibraryFile: async () => null }));
vi.mock("./useMobileGoatBotSession", () => ({ useMobileGoatBotSession: () => ({}) }));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./useMobileGoatBotModel", () => ({ useMobileGoatBotModelMenu: () => null }));
vi.mock("./useMobileGoatBotMemberModel", () => ({ useMobileGoatBotMemberModelMenu: () => null }));
vi.mock("./GoatBotModelPill", () => ({ GoatBotModelPill: () => null }));
// The composer is GoatBotScreen.composer.test's; these rows need only its box and Send.
vi.mock("./GoatBotComposer", () => import("./goatBotComposerTestStub"));
// A page the bot made is a WebView; its props stand in for it.
vi.mock("../threads/HtmlRenderWebView", async () => {
  const { Text } = await import("react-native");
  return {
    ThreadHtmlRender: (props: { render: { attachmentId: string; title: string }; threadId: string; frameWidth: number; slotId: string }) => (
      <Text>{`page[${props.render.attachmentId}|${props.render.title}|${props.threadId}|${props.frameWidth > 0}|${props.slotId}]`}</Text>
    ),
  };
});
const clipboard = vi.hoisted(() => ({ copy: vi.fn(async (_text: string) => true) }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: clipboard.copy }));
// The document sheet slides in unless Reduce Motion is on; this harness has no system setting.
vi.mock("../../lib/appState", async (original) => ({
  ...(await original<typeof import("../../lib/appState")>()),
  useReduceMotionEnabled: () => false,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: appearance.mode,
    appearance: { baseFontSize: appearance.baseFontSize },
    themeVariables: { "--color-icon-subtle": "#8a8a8a" },
  }),
}));
import { GoatBotTimelineRow } from "./GoatBotScreen";
import { GoatBotActivityLine, goatBotTime } from "./GoatBotMessageParts";

let h: NativeMemoryHarness;
let view: ReturnType<typeof renderNative>;
afterEach(async () => {
  await view?.unmount();
  h?.dispose();
  appearance.mode = "light";
  appearance.baseFontSize = 16;
});

const props = { canSend: true, onSend: () => true, onRetry: vi.fn(), onSelectThread: () => {} };
const bot = (overrides: Partial<Extract<GoatBotRow, { kind: "bot" }>> = {}): GoatBotRow => ({
  kind: "bot",
  id: "bot",
  text: "Progress update",
  createdAt: "2026-10-12T09:40:00Z",
  tone: "reply",
  proactive: false,
  replyTo: null,
  options: [],
  firstInGroup: true,
  groupPosition: "single",
  ...overrides,
});
const user = (
  delivery: Extract<GoatBotRow, { kind: "user" }>["delivery"],
  showReceipt: boolean,
): GoatBotRow => ({
  kind: "user",
  sendKey: null,
  requestKey: null,
  id: "user",
  text: "Hello",
  createdAt: "2026-10-12T09:40:00Z",
  firstInGroup: true,
  groupPosition: "single",
  delivery,
  showReceipt,
});
/**
 * The answers a question row offers. Its words are a long press surface (a Pressable with no label
 * in this harness) and Copy copies the message: both belong to the message, neither is an answer.
 */
const answerButtons = (container: Element) =>
  [...container.querySelectorAll("button")].filter((button) => {
    const label = button.getAttribute("aria-label");
    return label !== null && label !== "Copy message";
  });

it("sends a live-html visual's follow-up prompt to the bot, only while the chat can send", async () => {
  const onSend = vi.fn(() => true);
  h = createNativeMemoryHarness();
  view = renderNative(h, <GoatBotTimelineRow {...props} onSend={onSend} row={bot({ text: "Sales: **up**" })} />);
  await view.render();
  expect(markdown.onVisualFollowUp).toBeTypeOf("function");
  await act(async () => markdown.onVisualFollowUp?.("  Show March in detail "));
  expect(onSend).toHaveBeenCalledWith("Show March in detail");
  await view.unmount();
  view = renderNative(h, <GoatBotTimelineRow {...props} canSend={false} onSend={onSend} row={bot({ text: "Sales: **up**" })} />);
  await view.render();
  expect(markdown.onVisualFollowUp).toBeUndefined();
});

it("shows time in a same-day pause stamp", async () => {
  const now = Date.UTC(2026, 9, 21, 12);
  using _date = vi.spyOn(Date, "now").mockReturnValue(now);
  h = createNativeMemoryHarness();
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      row={{ kind: "day", id: "day", at: new Date(now).toISOString() }}
    />,
  );
  await view.render();
  expect(view.container.textContent).toContain("Today");
  expect(view.container.textContent).toMatch(/\d/);
});

it("shows a quiet Read receipt on the latest read user message and keeps unread/earlier receipts quiet", async () => {
  h = createNativeMemoryHarness();
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      row={user({ state: "read", readAt: "2026-10-12T09:41:00Z" }, true)}
    />,
  );
  await view.render();
  expect(view.container.textContent).toContain("Read");
  expect(view.container.textContent).toMatch(/^Hello.*\d/);
  // Earlier read messages (showReceipt: false) omit the Read receipt.
  await view.rerender(
    <GoatBotTimelineRow
      {...props}
      row={user({ state: "read", readAt: "2026-10-12T09:41:00Z" }, false)}
    />,
  );
  expect(view.container.textContent).not.toContain("Read");
  await view.rerender(<GoatBotTimelineRow {...props} row={user({ state: "delivered" }, true)} />);
  expect(view.container.textContent).not.toContain("Delivered");
  expect(view.container.textContent).not.toContain("Read");
  await view.rerender(<GoatBotTimelineRow {...props} row={user({ state: "sending" }, true)} />);
  expect(view.container.textContent).toContain("Sending…");
  await view.rerender(<GoatBotTimelineRow {...props} row={user({ state: "queued" }, true)} />);
  expect(view.container.textContent).toContain("Waiting to send");
});

it("offers retry only for a recoverable failure", async () => {
  h = createNativeMemoryHarness();
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      row={user({ state: "failed", clientKey: "r", rejectionReason: "Rejected" }, true)}
    />,
  );
  await view.render();
  expect(view.container.textContent).toContain("Rejected");
  expect(view.container.textContent).not.toContain("Retry");
  await view.rerender(
    <GoatBotTimelineRow {...props} row={user({ state: "failed", clientKey: "k" }, true)} />,
  );
  expect(view.container.textContent).toContain("Not Delivered");
  expect(view.container.textContent).toContain("Retry");
});

it("says a message held offline sends by itself, with Discard and no Retry, until the bot can take it (H-36)", async () => {
  h = createNativeMemoryHarness();
  const onDiscard = vi.fn();
  const held = user({ state: "failed", clientKey: "held", waitingForConnection: true }, true);
  view = renderNative(
    h,
    <GoatBotTimelineRow {...props} canSend={false} row={held} onDiscard={onDiscard} />,
  );
  await view.render();
  expect(view.container.textContent).toContain("Sends when back online");
  expect(view.container.textContent).not.toContain("Not Delivered");
  expect(view.container.textContent).not.toContain("Retry");
  expect(view.container.textContent).toContain("Discard");
  await view.rerender(<GoatBotTimelineRow {...props} canSend row={held} onDiscard={onDiscard} />);
  expect(view.container.textContent).toContain("Not Delivered");
  expect(view.container.textContent).toContain("Retry");
});

it("explains the 64 KB limit without Retry and wires Edit and Discard for permanent size rejection (#5823)", async () => {
  h = createNativeMemoryHarness();
  const onEdit = vi.fn();
  const onDiscard = vi.fn();
  const row = {
    ...user({ state: "failed", clientKey: "big", rejectionReason: "message is larger than 64 KB" }, true),
    text: "Very long prompt text",
  };
  view = renderNative(
    h,
    <GoatBotTimelineRow {...props} row={row} onEdit={onEdit} onDiscard={onDiscard} />,
  );
  await view.render();
  expect(view.container.textContent).toContain("64 KB");
  expect(view.container.textContent).not.toContain("Not Delivered");
  expect(view.container.textContent).not.toContain("Retry");
  expect(view.container.textContent).toContain("Edit");
  expect(view.container.textContent).toContain("Discard");
  await view.click("Edit");
  expect(onEdit).toHaveBeenCalledWith("big", "Very long prompt text");
  await view.click("Discard");
  expect(onDiscard).toHaveBeenCalledWith("big");
});

it("labels the first of the bot's unprompted updates and leaves its replies unheaded", async () => {
  h = createNativeMemoryHarness();
  view = renderNative(h, <GoatBotTimelineRow {...props} row={bot({ proactive: true })} />);
  await view.render();
  expect(view.container.textContent).toContain("GOAT Bot · Update");
  await view.rerender(<GoatBotTimelineRow {...props} row={bot({ proactive: false })} />);
  expect(view.container.textContent).not.toContain("GOAT Bot");
  await view.rerender(
    <GoatBotTimelineRow
      {...props}
      row={bot({ proactive: true, firstInGroup: false, groupPosition: "last" })}
    />,
  );
  expect(view.container.textContent).not.toContain("GOAT Bot");
});

it("shows the time under the last reply of a bot group, answered questions included", async () => {
  const time = goatBotTime("2026-10-12T09:40:00Z");
  h = createNativeMemoryHarness();
  view = renderNative(h, <GoatBotTimelineRow {...props} row={bot()} />);
  await view.render();
  expect(view.container.textContent).toContain(time);
  await view.rerender(
    <GoatBotTimelineRow {...props} row={bot({ answer: "Short", options: [] } as never)} />,
  );
  expect(view.container.textContent).toContain(time);
  await view.rerender(
    <GoatBotTimelineRow {...props} row={bot({ firstInGroup: true, groupPosition: "first" })} />,
  );
  expect(view.container.textContent).not.toContain(time);
});

it("names a member bot on its update and leaves a reply unlabeled", async () => {
  h = createNativeMemoryHarness();
  view = renderNative(
    h,
    <GoatBotTimelineRow {...props} botName="Scout" row={bot({ proactive: true })} />,
  );
  await view.render();
  expect(view.container.textContent).toContain("Scout · Update");
  expect(view.container.textContent).not.toContain("GOAT Bot · Update");
  await view.rerender(
    <GoatBotTimelineRow {...props} botName="Scout" row={bot({ proactive: false })} />,
  );
  expect(view.container.textContent).not.toContain("· Update");
});

it("ends a bot group with its time when the group's last row is a task card", async () => {
  const time = goatBotTime("2026-10-12T09:41:00Z");
  h = createNativeMemoryHarness();
  const task = (groupPosition: "last" | "middle"): GoatBotRow => ({
    kind: "task",
    id: "card",
    createdAt: "2026-10-12T09:41:00Z",
    firstInGroup: false,
    groupPosition,
    card: {
      key: "task-1",
      revision: 1,
      updatedAt: "2026-10-12T09:41:00Z",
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
  view = renderNative(h, <GoatBotTimelineRow {...props} row={task("last")} />);
  await view.render();
  expect(view.container.textContent).toContain(time);
  await view.rerender(<GoatBotTimelineRow {...props} row={task("middle")} />);
  expect(view.container.textContent).not.toContain(time);
});

it("shows a bot event as a centered note line", async () => {
  h = createNativeMemoryHarness();
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      row={{
        kind: "event",
        id: "event",
        text: "Routine Check in paused",
        createdAt: "2026-11-07T09:40:00Z",
        firstInGroup: true,
        groupPosition: "single",
      }}
    />,
  );
  await view.render();
  expect(view.container.textContent).toBe("Routine Check in paused");
});

describe("the progress line under the last message", () => {
  it("shows the working step beside a moving face, with no timer or disclosure", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(
      h,
      <GoatBotActivityLine
        botName="GOAT Bot"
        activity={{ state: "working", text: "Copying files" }}
        inView
      />,
    );
    await view.render();
    expect(view.container.textContent).toBe("face:working:true|shimmer:Copying files:true");
  });

  it("reads with the reading face and the sweep", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(
      h,
      <GoatBotActivityLine
        botName="GOAT Bot"
        activity={{ state: "reading", text: "Reading your message" }}
        inView
      />,
    );
    await view.render();
    expect(view.container.textContent).toBe("face:reading:true|shimmer:Reading your message:true");
  });

  it("holds a wait on the person still: the waiting face and plain text", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(
      h,
      <GoatBotActivityLine
        botName="GOAT Bot"
        activity={{
          state: "working",
          text: "Waiting for your answer",
          attention: "waiting",
          wait: "you",
        }}
        inView
      />,
    );
    await view.render();
    expect(view.container.textContent).toBe("face:waiting:true|Waiting for your answer");
  });

  it("stops the face and the sweep when the line is out of view", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(
      h,
      <GoatBotActivityLine
        botName="GOAT Bot"
        activity={{ state: "working", text: "Copying files" }}
        inView={false}
      />,
    );
    await view.render();
    expect(view.container.textContent).toBe("face:working:false|shimmer:Copying files:false");
  });
});

it("asks a question in one card with lettered choices and sends the pick to its task", async () => {
  h = createNativeMemoryHarness();
  const onSend = vi.fn(() => true);
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      onSend={onSend}
      row={bot({
        tone: "question",
        text: "Deploy now?",
        options: ["Yes", "Later"],
        answerTaskId: "task-1",
      })}
    />,
  );
  await view.render();
  expect(view.container.textContent).toContain("Deploy now?");
  expect(answerButtons(view.container).map((button) => button.getAttribute("aria-label"))).toEqual(
    ["A. Yes", "B. Later", "Something else"],
  );
  // Copy lives in the long press menu: no inline Copy under the question.
  expect(view.container.querySelector('[aria-label="Copy message"]')).toBeNull();
  await view.click("B. Later");
  // An older server names no question, so the pick goes to the task alone.
  expect(onSend).toHaveBeenCalledWith("Later", "task-1", undefined);
});

describe("a streaming reply's row", () => {
  const live = (itemId: string) =>
    liveText.atoms.get(`env/thread-bot/thread-bot/${itemId}`) as Atom.Writable<string | null>;
  const shown = (row: GoatBotRow, liveSourceThreadId: string | null, extra = {}) => (
    <GoatBotTimelineRow
      {...props}
      {...extra}
      row={row}
      environmentId={EnvironmentId.make("env")}
      threadId="thread-bot"
      liveSourceThreadId={liveSourceThreadId}
      streaming={liveSourceThreadId !== null}
    />
  );

  it("shows the reply's live text over the text its row was built with, and its own until there is any", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(h, shown(bot({ id: "reply", text: "Look" }), "thread-bot"));
    await view.render();
    expect(view.container.textContent).toContain("Look");

    await act(async () => h.registry.set(live("reply"), "Looking at **the disks**"));
    expect(view.container.textContent).toContain("md[Looking at **the disks**]");

    await act(async () => h.registry.set(live("reply"), "Looking at **the disks** now"));
    expect(view.container.textContent).toContain("md[Looking at **the disks** now]");

    // Finished: the screen stops naming its source and the rebuilt row carries the final text.
    await view.rerender(shown(bot({ id: "reply", text: "Done: **all disks**" }), null));
    expect(view.container.textContent).toContain("md[Done: **all disks**]");
  });

  it("hands a streaming question's live words to Something else", async () => {
    h = createNativeMemoryHarness();
    const onSomethingElse = vi.fn();
    const question = bot({
      id: "ask",
      tone: "question",
      text: "Deploy",
      options: ["Yes", "Later"],
      answerTaskId: "task-1",
    });
    view = renderNative(h, shown(question, "thread-bot", { onSomethingElse }));
    await view.render();
    await act(async () => h.registry.set(live("ask"), "Deploy now?"));
    expect(view.container.textContent).toContain("Deploy now?");
    await view.click("Something else");
    expect(onSomethingElse).toHaveBeenCalledWith(
      expect.objectContaining({ rowId: "ask", question: "Deploy now?" }),
    );
  });

  it("never reads live text for a row whose reply is not arriving", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(h, shown(bot({ id: "done", text: "Finished" }), null));
    await view.render();
    expect(liveText.atoms.has("env/thread-bot/thread-bot/done")).toBe(false);
    expect(view.container.textContent).toContain("Finished");
  });
});

it("ends an open question with a Something else row that hands over to the composer", async () => {
  h = createNativeMemoryHarness();
  const onSomethingElse = vi.fn();
  const onSend = vi.fn(() => true);
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      onSend={onSend}
      onSomethingElse={onSomethingElse}
      row={bot({ tone: "question", text: "Deploy now?", options: ["Yes", "Later"] })}
    />,
  );
  await view.render();
  expect(view.container.textContent).toContain("CSomething else");
  await view.click("Something else");
  expect(onSomethingElse).toHaveBeenCalledTimes(1);
  expect(onSend).not.toHaveBeenCalled();
});

it("keeps an answered question's card with the question and only the picked choice", async () => {
  h = createNativeMemoryHarness();
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      row={bot({
        tone: "question",
        text: "Deploy now?",
        options: [],
        choices: ["Yes", "Later"],
        answer: "Later",
        answerIndex: 1,
      })}
    />,
  );
  await view.render();
  const text = view.container.textContent ?? "";
  expect(text).toContain("Deploy now?");
  expect(text).toContain("BLater");
  expect(text).not.toContain("Yes");
  expect(text).not.toContain("Answered");
  expect(answerButtons(view.container)).toHaveLength(0);
});

it("offers no pick while the bot cannot take a message", async () => {
  h = createNativeMemoryHarness();
  const onSend = vi.fn(() => true);
  view = renderNative(
    h,
    <GoatBotTimelineRow
      {...props}
      canSend={false}
      onSend={onSend}
      row={bot({ tone: "question", text: "Deploy now?", options: ["Yes", "Later"] })}
    />,
  );
  await view.render();
  const buttons = answerButtons(view.container);
  expect(buttons.map((button) => button.disabled)).toEqual([true, true, true]);
  await view.click("A. Yes");
  expect(onSend).not.toHaveBeenCalled();
});

// Turn items for the shared timeline, so these tests read the answered state the way the screen does.
const at = (second: number) => `2026-10-12T12:00:0${second}Z`;
function turnBase(id: string, second: number) {
  const time = DateTime.makeUnsafe(at(second));
  return {
    id: TurnItemId.make(id),
    threadId: ThreadId.make("thread-bot"),
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "completed" as const,
    title: null,
    startedAt: time,
    completedAt: time,
    updatedAt: time,
  };
}
const askedItem = {
  ...turnBase("b1", 1),
  type: "assistant_message",
  messageId: MessageId.make("m-b1"),
  text: "Which one?",
  streaming: false,
} satisfies OrchestrationV2TurnItem;
const sentItem = (text: string) =>
  ({
    ...turnBase("u1", 2),
    type: "user_message",
    messageId: MessageId.make("m-u1"),
    inputIntent: "turn_start",
    text,
    attachments: [],
    createdBy: "user",
    creationSource: "mobile",
  }) satisfies OrchestrationV2TurnItem;
const cardItem = {
  ...turnBase("n1", 0),
  type: "notification",
  source: { kind: "background_task" },
  outcome: "updated",
  summary: "Work updated",
} satisfies OrchestrationV2TurnItem;
const question: GoatBotMessagePresentation = {
  tone: "question",
  readAt: null,
  requestKey: null,
  options: ["CI fix", "Release"],
};
const taskQuestion: GoatBotMessagePresentation = {
  ...question,
  taskId: "proposal",
  questionId: "q-pick",
};
const taskCard = (openQuestionIds: ReadonlyArray<string>): GoatBotTaskCard => ({
  key: "proposal",
  revision: 2,
  updatedAt: at(0),
  title: "Pick a fix",
  statusLabel: "Working",
  tone: "active",
  sourceLabel: null,
  summary: null,
  attentionLabel: null,
  pullRequests: [],
  target: { kind: "none", label: "Pick a fix" },
  askInChat: true,
  openQuestionIds,
});
const sending = (text: string, state: GoatBotPendingInput["state"]): GoatBotPendingInput => ({
  clientKey: "c1",
  text,
  createdAt: at(2),
  state,
  requestKey: null,
});

function questionFrom(input: {
  readonly items: ReadonlyArray<OrchestrationV2TurnItem>;
  readonly pending?: ReadonlyArray<GoatBotPendingInput>;
  readonly messages?: Record<string, GoatBotMessagePresentation>;
  readonly cards?: Record<string, GoatBotTaskCard>;
}): GoatBotRow {
  const messages = input.messages ?? { b1: question };
  const rows = buildGoatBotTimeline({
    visibleTurnItems: input.items.map((item, position) => ({
      position,
      visibility: "local",
      sourceThreadId: item.threadId,
      sourceItemId: item.id,
      item,
    })),
    pendingInputs: [...(input.pending ?? [])],
    readers: {
      message: (item) => messages[item.id] ?? null,
      taskCard: (item) => input.cards?.[item.id] ?? null,
    },
    taskId: null,
  });
  const row = rows.find((entry) => entry.id === "b1");
  if (row === undefined) throw new Error("The question row is missing.");
  return row;
}

describe("a question in the chat folds to the answer the person sent", () => {
  const shown = async (row: GoatBotRow) => {
    h = createNativeMemoryHarness();
    view = renderNative(h, <GoatBotTimelineRow {...props} row={row} />);
    await view.render();
    return {
      text: view.container.textContent ?? "",
      buttons: answerButtons(view.container).map((button) => button.getAttribute("aria-label")),
    };
  };

  it("shows a pick on its way as the chosen row, sending, under the kept question", async () => {
    const { text, buttons } = await shown(
      questionFrom({ items: [askedItem], pending: [sending("Release", "sending")] }),
    );
    expect(text).toContain("Which one?");
    expect(text).toContain("BReleaseSending…");
    expect(text).not.toContain("CI fix");
    expect(buttons).toEqual([]);
  });

  it("keeps only the question when the reply was typed, leaving the reply its own message", async () => {
    const { text, buttons } = await shown(
      questionFrom({ items: [askedItem, sentItem("Neither, wait for Monday")] }),
    );
    expect(text).toContain("Which one?");
    expect(text).not.toContain("Neither, wait for Monday");
    expect(text).not.toContain("Answered");
    expect(buttons).toEqual([]);
  });

  it("keeps the choices when the answer failed to send", async () => {
    const { text, buttons } = await shown(
      questionFrom({ items: [askedItem], pending: [sending("Release", "failed")] }),
    );
    expect(text).toContain("Which one?");
    expect(text).not.toContain("Sending…");
    expect(buttons).toEqual(["A. CI fix", "B. Release", "Something else"]);
  });

  it("leaves a later message its own once the task closed the question", async () => {
    const { text, buttons } = await shown(
      questionFrom({
        items: [cardItem, askedItem, sentItem("Release")],
        messages: {
          b1: taskQuestion,
          u1: { tone: "reply", readAt: at(2), requestKey: "in-1", taskId: "proposal" },
        },
        cards: { n1: taskCard([]) },
      }),
    );
    expect(text).toContain("Which one?");
    expect(text).not.toContain("Release");
    expect(buttons).toEqual([]);
  });

  it("folds a pick sent while the task's card still lists the question into that question", async () => {
    const { text, buttons } = await shown(
      questionFrom({
        items: [cardItem, askedItem, sentItem("Release")],
        messages: {
          b1: taskQuestion,
          u1: { tone: "reply", readAt: null, requestKey: "in-1", taskId: "proposal" },
        },
        cards: { n1: taskCard(["q-pick"]) },
      }),
    );
    expect(text).toContain("Which one?");
    expect(text).toContain("BRelease");
    expect(text).not.toContain("CI fix");
    expect(buttons).toEqual([]);
  });

  it("keeps a task's choices open after a typed reply until its card drops the question", async () => {
    const typed = (openQuestionIds: ReadonlyArray<string>) =>
      shown(
        questionFrom({
          items: [cardItem, askedItem, sentItem("Neither, wait for Monday")],
          messages: {
            b1: taskQuestion,
            u1: { tone: "reply", readAt: null, requestKey: "in-1" },
          },
          cards: { n1: taskCard(openQuestionIds) },
        }),
      );
    expect((await typed(["q-pick"])).buttons).toEqual([
      "A. CI fix",
      "B. Release",
      "Something else",
    ]);
    await view.unmount();
    h.dispose();
    const closed = await typed([]);
    expect(closed.text).toContain("Which one?");
    expect(closed.buttons).toEqual([]);
  });
});

describe("a reply with a table", () => {
  const table = ["| Step | Result |", "| --- | --- |", "| Read | [notes](goat-thread://v1/t-1) |"];
  const render = async (row: GoatBotRow) => {
    h = createNativeMemoryHarness();
    view = renderNative(h, <GoatBotTimelineRow {...props} row={row} />);
    await view.render();
    return view.container.textContent ?? "";
  };

  it("puts the intro, the table and the closing in cards of their own, captioned once", async () => {
    const text = await render(
      bot({ text: ["Done.", "", ...table, "", "Ask again any time."].join("\n") }),
    );
    const intro = text.indexOf("Done.");
    const grid = text.indexOf("md[| Step | Result |");
    const closing = text.indexOf("Ask again any time.");
    expect(intro).toBeGreaterThanOrEqual(0);
    expect(grid).toBeGreaterThan(intro);
    expect(closing).toBeGreaterThan(grid);
    expect(text.split(goatBotTime("2026-10-12T09:40:00Z")).length - 1).toBe(1);
    expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(1);
  });

  it("copies the table as tab-separated cells for a spreadsheet, says so, and says when it could not", async () => {
    clipboard.copy.mockClear();
    await render(bot({ text: ["Done.", "", ...table].join("\n") }));
    await view.click("Copy table");
    // The cells as drawn, the way the web chat copies a table (W3-Chat): a link copies as its words.
    expect(clipboard.copy).toHaveBeenCalledWith("Step\tResult\nRead\tnotes", { target: "table" });
    expect(view.container.querySelector('[aria-label="Copied"]')).not.toBeNull();
    expect(h.announcements).toEqual(["Table copied"]);
    await view.unmount();
    h.dispose();

    clipboard.copy.mockImplementationOnce(async () => false);
    await render(bot({ text: table.join("\n") }));
    await view.click("Copy table");
    expect(view.container.querySelector('[aria-label="Copy table"]')).not.toBeNull();
    expect(h.announcements).toEqual(["Couldn't copy the table"]);
  });

  it("says how the newest copy went, ignoring older or unmounted ones", async () => {
    clipboard.copy.mockClear();
    await render(bot({ text: table.join("\n") }));
    await view.click("Copy table");
    clipboard.copy.mockImplementationOnce(async () => false);
    await view.click("Copied");
    expect(view.container.querySelector('[aria-label="Copy table"]')).not.toBeNull();
    expect(h.announcements).toEqual(["Table copied", "Couldn't copy the table"]);

    const slow = Promise.withResolvers<boolean>();
    clipboard.copy.mockImplementationOnce(() => slow.promise);
    clipboard.copy.mockImplementationOnce(async () => false);
    await view.click("Copy table");
    await view.click("Copy table");
    await act(async () => slow.resolve(true));
    expect(view.container.querySelector('[aria-label="Copied"]')).toBeNull();
    expect(h.announcements.slice(2)).toEqual(["Couldn't copy the table"]);

    const pending = Promise.withResolvers<boolean>();
    clipboard.copy.mockImplementationOnce(() => pending.promise);
    await view.click("Copy table");
    await view.unmount();
    await act(async () => pending.resolve(true));
    expect(h.announcements.slice(3)).toEqual([]);
  });

  it("keeps a reply whole when a list item or quote defines one of its links", async () => {
    for (const definition of ["- [x]: https://example.com", "> [x]: https://example.com"]) {
      await render(bot({ text: ["See [notes][x].", "", ...table, "", definition].join("\n") }));
      expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(0);
      await view.unmount();
      h.dispose();
    }
    await render(bot({ text: "x" }));
  });

  it("cards a table indented under a quote that a blank line ended, and leaves one a list item holds", async () => {
    const indented = table.map((line) => `  ${line}`);
    await render(bot({ text: ["> A note first.", "", ...indented].join("\n") }));
    expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(1);
    await view.unmount();
    h.dispose();
    // Two spaces under "- " still belong to the list item, so the table stays in it.
    await render(bot({ text: ["- A step first", "", ...indented].join("\n") }));
    expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(0);
  });

  it("leaves a table in the bubble when nested lists or quotes above could still hold it", async () => {
    const indented = table.map((line) => `  ${line}`);
    for (const above of [
      ["- An outer step", "  - An inner step"],
      ["- A step", "  > A quote inside it"],
      ["- An outer step", "\t- An inner step"],
    ]) {
      await render(bot({ text: [...above, "", ...indented].join("\n") }));
      expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(0);
      await view.unmount();
      h.dispose();
    }
    await render(bot({ text: "x" }));
  });

  it("keeps a table card in place while the reply streams on", async () => {
    clipboard.copy.mockClear();
    const opening = ["Done.", "", ...table].join("\n");
    await render(bot({ text: opening }));
    await view.click("Copy table");
    expect(view.container.querySelector('[aria-label="Copied"]')).not.toBeNull();
    await view.rerender(
      <GoatBotTimelineRow
        {...props}
        row={bot({ text: `${opening} more\n\nAnd a closing line.` })}
      />,
    );
    // The same card is still there, so its feedback is too.
    expect(view.container.querySelector('[aria-label="Copied"]')).not.toBeNull();
  });

  it("gives every table its own card, and keeps a question in one card", async () => {
    await render(bot({ text: [...table, "", "Then:", "", ...table].join("\n") }));
    expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(2);
    await view.unmount();
    h.dispose();

    await render(
      bot({ tone: "question", text: ["Which?", "", ...table].join("\n"), options: ["Read"] }),
    );
    expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(0);
  });
});

describe("a long structured answer", () => {
  const table = ["| Step | Result |", "| --- | --- |", "| Read | done |"];
  const section = (title: string) =>
    [`## ${title}`, "", "This section explains the finding in detail. ".repeat(6).trim(), ""];
  const report = [
    "# Quarterly report",
    "",
    ...section("Summary"),
    ...table,
    "",
    ...section("Next steps"),
  ].join("\n");

  it("shows the answer once in the chat, folded with Show more, with no document card repeating it", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(h, <GoatBotTimelineRow {...props} row={bot({ text: report })} />);
    await view.render();
    expect(view.container.querySelector('[aria-label^="Open "]')).toBeNull();
    expect(view.container.textContent).not.toContain("2 sections");
    // The table keeps its card and Copy table in the chat.
    expect(view.container.querySelectorAll('[aria-label="Copy table"]')).toHaveLength(1);
    expect(view.container.textContent).toContain("This section explains the finding");
    await view.click("Show more");
    expect(view.container.querySelector('[aria-label="Show less"]')).not.toBeNull();
  });
});

describe("event lines", () => {
  const event = (
    subject?: { kind: "routine" | "task"; id: string; name: string },
    text = "Routine Daily check ran",
  ): GoatBotRow =>
    ({
      kind: "event",
      id: "event",
      text,
      createdAt: "2026-10-12T09:40:00Z",
      ...(subject ? { subject } : {}),
    }) as GoatBotRow;

  it("stays plain text when it names nothing, or nothing here can open it", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(h, <GoatBotTimelineRow {...props} row={event()} />);
    await view.render();
    expect(view.container.querySelector("button")).toBeNull();
    await view.rerender(
      <GoatBotTimelineRow
        {...props}
        row={event({ kind: "routine", id: "routine-1", name: "Daily check" })}
      />,
    );
    expect(view.container.querySelector("button")).toBeNull();
    expect(view.container.textContent).toContain("Routine Daily check ran");
  });
});

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

describe("live visuals and pages in the bot chat", () => {
  const visual = [
    "Here is the trend:",
    "",
    "```live-html",
    "<div class=\"viz-card\">" + "<p>row</p>".repeat(80) + "</div>",
    "```",
    "",
    ...Array.from({ length: 14 }, (_, index) => `Line ${index + 1} of notes.`),
  ].join("\n");

  it("never folds a reply holding a live visual (GoatBotReplyCards.visual.test checks its width)", async () => {
    h = createNativeMemoryHarness();
    view = renderNative(h, <GoatBotTimelineRow {...props} row={bot({ text: visual })} />);
    await view.render();
    expect(view.container.textContent).toContain("live-html");
    expect(view.container.textContent).not.toContain("Show more");
    // The same length without a visual still folds.
    await view.rerender(
      <GoatBotTimelineRow {...props} row={bot({ text: visual.replace("```live-html", "```html") })} />,
    );
    expect(view.container.textContent).toContain("Show more");
  });

  it("draws a page the bot made with html.render inline, in its thread, at the chat's width", async () => {
    h = createNativeMemoryHarness();
    const row: GoatBotRow = {
      kind: "html-render",
      id: "h-1",
      createdAt: "2026-10-12T09:40:00Z",
      render: { attachmentId: "page-1", title: "Weekly report", height: 320 },
      firstInGroup: true,
      groupPosition: "single",
    };
    view = renderNative(
      h,
      <GoatBotTimelineRow {...props} row={row} environmentId={EnvironmentId.make("env-1")} threadId="bot-thread" />,
    );
    await view.render();
    // The page's WebView loads lazily, only when a chat shows one.
    for (let tick = 0; tick < 5; tick++) await act(async () => await new Promise((resolve) => setTimeout(resolve, 0)));
    expect(view.container.textContent).toContain("page[page-1|Weekly report|bot-thread|true|goat-bot:html-render:h-1]");
    // Without the conversation's thread there is nowhere to read the page from.
    await view.rerender(<GoatBotTimelineRow {...props} row={row} environmentId={EnvironmentId.make("env-1")} />);
    expect(view.container.textContent).not.toContain("page[");
  });
});

it.each([
  ["Decision answered: Style\nDecision id: decision:t:q\nAnswer: One line\nAnswered by: the person", "Answered · One line"],
  ['[GOAT: the agent in GOAT thread "worker" sent this message, not the user.]\n\n<goat_skill name="x">hidden</goat_skill>', "Update from another thread"],
])("renders an internal delivery as a plain event without a receipt", async (text, expected) => {
  const item = { ...sentItem(text), createdBy: "system" as const };
  const rows = buildGoatBotTimeline({
    visibleTurnItems: [{ item, sourceThreadId: item.threadId, sourceItemId: item.id, visibility: "local", position: 0 }],
    readers: { message: () => null, taskCard: () => null },
    pendingInputs: [],
  });
  const row = rows.find((entry) => entry.kind !== "day")!;
  expect(row.kind).toBe("event");
  h = createNativeMemoryHarness();
  view = renderNative(h, <GoatBotTimelineRow {...props} row={row} />);
  await view.render();
  expect(view.container.textContent).toBe(expected);
  expect(view.container.querySelector("button")).toBeNull();
});
