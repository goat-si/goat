// @vitest-environment jsdom
import { EnvironmentId, ProviderDriverKind, ThreadId } from "@goat2/contracts";
import type { VoiceInputState } from "@goat2/client-runtime/voice-input";
import { AsyncResult } from "effect/reactivity";
import { act, useImperativeHandle, useState, type ReactNode, type RefObject } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

import type { DraftComposerAttachment } from "../../lib/composerImages";
import type { ComposerEditorHandle, ComposerEditorProps } from "../../native/GoatComposerEditor";
import { COLLAPSED_EDITOR_DEFAULT_INSET } from "../threads/composer-editor-inset";

type Props = {
  children?: ReactNode;
  className?: string;
  accessibilityLabel?: string;
  accessibilityElementsHidden?: boolean;
  disabled?: boolean;
  onPress?: () => void;
  style?: unknown;
  testID?: string;
};
// The coding composer's native editor stands in: the props it was last drawn with, and its handle.
const editor = vi.hoisted(() => ({
  props: null as ComposerEditorProps | null,
  handle: { focus: vi.fn(), blur: vi.fn(), setSelection: vi.fn() },
  // Pasted images the composer refused, whose native copies it deletes.
  discarded: vi.fn(),
}));
// Settings > Keyboard, as the app's preferences atom reads it.
const preferences = vi.hoisted(() => ({
  enterBehavior: undefined as "send" | "newline" | undefined,
}));
vi.mock("../../state/preferences", () => ({ mobilePreferencesAtom: { label: "preferences" } }));
vi.mock("@effect/atom-react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@effect/atom-react")>()),
  useAtomValue: () => AsyncResult.success({ composerEnterBehavior: preferences.enterBehavior }),
}));
vi.mock("../../native/GoatComposerEditor", () => ({
  ComposerEditor: (props: ComposerEditorProps) => {
    editor.props = props;
    useImperativeHandle(props.ref, () => editor.handle);
    return (
      <input
        aria-label={props.placeholder}
        data-editor="native"
        data-multiline={String(props.multiline)}
        value={props.value}
        readOnly={props.readOnly === true || props.editable === false}
        onChange={(event) => props.onChangeText(event.currentTarget.value)}
      />
    );
  },
}));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  I18nManager: { isRTL: false },
  useWindowDimensions: () => ({ width: 390, height: 844, scale: 3, fontScale: 1 }),
  Linking: { openSettings: async () => {} },
  BackHandler: { addEventListener: () => ({ remove: () => {} }) },
  ActivityIndicator: () => <span data-busy />,
  ScrollView: (props: Props) => (
    <div
      data-testid={props.testID}
      data-class={props.className}
      data-style={JSON.stringify(props.style ?? null)}
    >
      {props.children}
    </div>
  ),
  View: (props: Props) => (
    <div
      data-testid={props.testID}
      data-class={props.className}
      data-style={JSON.stringify(props.style ?? null)}
    >
      {props.children}
    </div>
  ),
  Text: (props: Props) => <span>{props.children}</span>,
  Pressable: (props: Props & { accessible?: boolean }) =>
    props.accessible === false ? (
      <div data-row="box">{props.children}</div>
    ) : (
      <button
        aria-label={props.accessibilityLabel}
        disabled={props.disabled}
        onClick={props.onPress}
      >
        {props.children}
      </button>
    ),
  TextInput: (props: {
    accessibilityLabel?: string;
    value?: string;
    editable?: boolean;
    multiline?: boolean;
    onChangeText?: (text: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      data-raw-text-input
      data-multiline={String(props.multiline)}
      value={props.value ?? ""}
      readOnly={props.editable === false}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain, reduceMotion: () => chain };
  const easing = (value: unknown) => value;
  return {
    default: {
      View: (props: Props) => (
        <div
          data-class={props.className}
          aria-hidden={props.accessibilityElementsHidden ? "true" : undefined}
          data-style={JSON.stringify(props.style ?? null)}
        >
          {props.children}
        </div>
      ),
    },
    FadeOut: chain,
    Easing: { out: easing, inOut: easing, cubic: easing, quad: easing },
    ReduceMotion: { System: "system" },
    runOnJS:
      <A extends unknown[]>(fn: (...args: A) => void) =>
      (...args: A) =>
        fn(...args),
    useReducedMotion: () => true,
    useSharedValue: <T,>(value: T) => {
      const shared = { value, set: (next: T) => void (shared.value = next) };
      return shared;
    },
    useAnimatedStyle: (style: () => object) => style(),
    withTiming: <T,>(value: T) => value,
  };
});
vi.mock("../../components/ComposerToolbar", () => ({
  ComposerActionButton: (props: Props) => (
    <button
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    />
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../threads/ComposerSurface", () => ({
  ComposerSurface: (props: Props) => <div data-testid="surface">{props.children}</div>,
}));
vi.mock("../threads/composerVisualConstants", () => ({ COMPOSER_ATTACHMENT_ENTERING: undefined }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useComposerTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
  useScaledTextRole: () => ({ fontSize: 14, lineHeight: 19 }),
}));
vi.mock("../../lib/mobileTheme", () => ({ themeColorWithAlpha: () => "#000" }));
vi.mock("./GoatBotComposerAttachments", () => ({
  GoatBotAttachmentStrip: () => <div data-testid="attachment-strip" />,
  discardGoatBotPaste: editor.discarded,
}));
vi.mock("./GoatBotFace", () => ({
  GoatBotFaceAvatar: (props: { emoji?: string | null; accent?: { background?: string } | null }) => (
    <span data-bot-avatar="" data-emoji={props.emoji ?? ""} data-accent={props.accent?.background ?? ""} />
  ),
}));
vi.mock("./GoatBotModelPill", () => ({
  GoatBotModelPill: (props: { menu: { accessibilityLabel: string }; iconOnly?: boolean }) => (
    <button
      aria-label={props.menu.accessibilityLabel}
      data-icon-only={String(Boolean(props.iconOnly))}
    />
  ),
}));
// The app-wide voice input stands in: its state is the test's, and the composer's wiring is kept.
const voice = vi.hoisted(() => ({
  state: { phase: "idle", error: null, errorAction: null } as VoiceInputState,
  available: true,
  input: null as null | {
    ownerKey: string | null;
    environmentId?: string | null;
    threadId?: string | null;
    label: string;
    readDraftMessage: () => string | null;
    onChangeDraftMessage: (text: string) => void;
    disabled?: boolean;
  },
  start: vi.fn(),
  stop: vi.fn(),
  cancel: vi.fn(),
}));
vi.mock("../voice-input/useVoiceInputController", () => ({
  useVoiceInputController: (input: NonNullable<typeof voice.input>) => {
    voice.input = input;
    const busy = voice.state.phase !== "idle" && voice.state.phase !== "error";
    return {
      isAvailable: voice.available,
      state: voice.state,
      audioLevels: { value: [] },
      elapsedSeconds: 3,
      isBusy: busy,
      freezesEditor: busy,
      blocksSubmission: busy,
      start: voice.start,
      stop: voice.stop,
      cancel: voice.cancel,
    };
  },
}));

import { changeLiveCall, endLiveCall } from "../../state/liveCall";
import { GoatBotComposer } from "./GoatBotComposer";
import type { GoatBotTriggerSources } from "./goatBotComposerTriggers";
import type { GoatBotVoiceTarget } from "./useGoatBotDictation";
import type { GoatBotComposerStopControl } from "./useGoatBotTurnStop";

const target: GoatBotVoiceTarget = {
  botId: "main",
  ownerKey: "goat-bot:goat2-mbp:bot-session:",
  environmentId: EnvironmentId.make("goat2-mbp"),
  threadId: ThreadId.make("bot-session"),
};
const menu = {
  label: "Claude Opus 5.5",
  accessibilityLabel: "GOAT Bot model: Claude Opus 5.5",
  provider: ProviderDriverKind.make("claudeAgent"),
  title: "GOAT Bot model",
  items: [],
  opens: true,
  canChange: true,
  select: () => {},
};
const sampleAttachment: DraftComposerAttachment = {
  id: "att-1",
  type: "file",
  name: "notes.txt",
  mimeType: "text/plain",
  sizeBytes: 12,
  fileUri: "file:///notes.txt",
};

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
  endLiveCall();
  voice.state = { phase: "idle", error: null, errorAction: null };
  voice.available = true;
  voice.input = null;
  voice.start.mockReset();
  voice.stop.mockReset();
  voice.cancel.mockReset();
  editor.props = null;
  preferences.enterBehavior = undefined;
  editor.handle.focus.mockReset();
  editor.handle.blur.mockReset();
  editor.handle.setSelection.mockReset();
});

async function draw(
  options: {
    voice?: GoatBotVoiceTarget | null;
    initial?: string;
    attachments?: ReadonlyArray<DraftComposerAttachment>;
    editable?: boolean;
    inputRef?: RefObject<ComposerEditorHandle | null>;
    onPasteImages?: (uris: ReadonlyArray<string>) => void;
    triggerSources?: GoatBotTriggerSources | null;
    onOpenModelSettings?: () => void;
    turnStop?: GoatBotComposerStopControl | null;
  } = {},
) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  const sent = vi.fn();
  let currentAttachments = options.attachments ?? [];
  let rerender: (next?: {
    attachments?: ReadonlyArray<DraftComposerAttachment>;
  }) => Promise<void> = async () => {};
  function Chat(props: { attachments: ReadonlyArray<DraftComposerAttachment> }) {
    const [text, setText] = useState(options.initial ?? "");
    return (
      <GoatBotComposer
        title="GOAT Bot"
        inputRef={options.inputRef ?? { current: null }}
        text={text}
        onChangeText={setText}
        editable={options.editable ?? true}
        canSend={text.trim().length > 0 || props.attachments.length > 0}
        onSend={sent}
        turnStop={options.turnStop}
        plus={<button aria-label="Add to message" />}
        modelMenu={menu}
        voice={options.voice === undefined ? target : options.voice}
        attachments={props.attachments}
        environmentId={null}
        onRemoveAttachment={() => {}}
        onPasteImages={options.onPasteImages}
        paddingStyle={undefined}
        triggerSources={options.triggerSources}
        onOpenModelSettings={options.onOpenModelSettings}
      />
    );
  }
  await act(async () => root.render(<Chat attachments={currentAttachments} />));
  rerender = (next) => {
    if (next?.attachments !== undefined) currentAttachments = next.attachments;
    return act(async () => root.render(<Chat attachments={currentAttachments} />));
  };
  unmount = () => act(async () => root.unmount());
  const visible = (node: Element) => node.closest('[aria-hidden="true"]') === null;
  const controls = () =>
    [...container.querySelectorAll("input, button")]
      .filter(visible)
      .map((node) => node.getAttribute("aria-label"));
  const box = () =>
    container.querySelector<HTMLInputElement>('input[aria-label="Message GOAT Bot"]');
  const button = (label: string) =>
    [...container.querySelectorAll<HTMLButtonElement>(`button[aria-label="${label}"]`)].find(
      visible,
    ) ?? null;
  const modelButton = () => button(menu.accessibilityLabel);
  return { container, controls, box, button, modelButton, sent, rerender };
}

it("renders a compact 1-row glass pill when empty or short, and expands to 2 rows on wrap or attachments", async () => {
  const chat = await draw();
  expect(chat.controls()).toEqual([
    "Add to message",
    "Message GOAT Bot",
    menu.accessibilityLabel,
    "Start dictation",
    "Start live voice",
  ]);
  expect(chat.box()?.getAttribute("data-multiline")).toBe("true");
  expect(chat.modelButton()?.getAttribute("data-icon-only")).toBe("true");
  expect(chat.button("Start live voice")?.disabled).toBe(false);

  // Adding an attachment forces 2-row expansion and reveals the full model label.
  await chat.rerender({ attachments: [sampleAttachment] });
  expect(chat.container.querySelector('[data-testid="attachment-strip"]')).not.toBeNull();
  expect(chat.modelButton()?.getAttribute("data-icon-only")).toBe("false");
  expect(chat.button("Send message")?.disabled).toBe(false);

  // Removing attachments returns to compact 1-row pill when text is empty.
  await chat.rerender({ attachments: [] });
  expect(chat.modelButton()?.getAttribute("data-icon-only")).toBe("true");

  // Wrapping onto 2+ lines expands to 2 rows and reveals the full model label.
  await act(async () => voice.input?.onChangeDraftMessage("Line one\nLine two"));
  await act(async () => {
    editor.props?.onContentSizeChange?.({ width: 160, height: 44 });
  });
  expect(chat.modelButton()?.getAttribute("data-icon-only")).toBe("false");
});

// Real iPhone (build 29941161): a raw multiline TextInput padded by the editor inset on top of
// UITextView's own inset, fed its padded content size back into the compact editor, so the empty
// box's placeholder and caret bounced out of the 36pt clipped slot. The coding composer's native
// editor owns the inset and reports unpadded text height.
it("draws the box with the coding composer's native editor and its compact props, without padding of its own", async () => {
  const inputRef: RefObject<ComposerEditorHandle | null> = { current: null };
  const chat = await draw({ inputRef });
  expect(chat.container.querySelector("[data-raw-text-input]")).toBeNull();
  expect(chat.box()?.getAttribute("data-editor")).toBe("native");
  const empty = editor.props;
  expect(empty).toMatchObject({
    value: "",
    multiline: true,
    placeholder: "Message GOAT Bot",
    editable: true,
    readOnly: false,
    singleLineCentered: true,
    scrollEnabled: true,
    contentInsetVertical: COLLAPSED_EDITOR_DEFAULT_INSET,
    style: { flex: 1 },
    textStyle: { fontSize: 16, lineHeight: 22 },
  });
  expect(typeof empty?.onContentSizeChange).toBe("function");
  expect(JSON.stringify([empty?.style, empty?.textStyle])).not.toMatch(/padding/i);
  // Return sends nothing from an empty box.
  expect(empty?.onSubmit).toBeUndefined();

  // The screen's handle is the editor's, so a caret it places lands in the box.
  inputRef.current?.setSelection({ start: 0, end: 0 });
  expect(editor.handle.setSelection).toHaveBeenCalledWith({ start: 0, end: 0 });

  // Wrapping expands the box; back to one line it collapses and centers the line again.
  await act(async () => voice.input?.onChangeDraftMessage("Line one\nLine two"));
  await act(async () => editor.props?.onContentSizeChange?.({ width: 160, height: 44 }));
  expect(editor.props?.singleLineCentered).toBe(false);
  await act(async () => voice.input?.onChangeDraftMessage("Line one"));
  await act(async () => editor.props?.onContentSizeChange?.({ width: 60, height: 22 }));
  expect(editor.props?.singleLineCentered).toBe(true);

  // A hardware Return sends what is in the box.
  await act(async () => editor.props?.onSubmit?.(false));
  expect(chat.sent).toHaveBeenCalledTimes(1);

  // Attachments keep the box expanded.
  await chat.rerender({ attachments: [sampleAttachment] });
  expect(editor.props?.singleLineCentered).toBe(false);
});

it("freezes the box read-only during dictation without taking the keyboard, and follows a closed chat", async () => {
  const chat = await draw({ initial: "Hello" });
  expect(editor.props).toMatchObject({ editable: true, readOnly: false });
  expect(editor.props?.onSubmit).toBeTypeOf("function");
  voice.state = { phase: "recording", error: null, errorAction: null };
  await chat.rerender();
  // editable stays on so iOS keeps focus and the keyboard; readOnly blocks typing.
  expect(editor.props).toMatchObject({ editable: true, readOnly: true });
  expect(editor.props?.onSubmit).toBeUndefined();
  await unmount?.();
  voice.state = { phase: "idle", error: null, errorAction: null };

  await draw({ initial: "Hello", editable: false });
  expect(editor.props?.editable).toBe(false);
});

it("starts dictation for this chat's own owner and destination, and writes the transcript into the box", async () => {
  const chat = await draw({ initial: "Check " });
  expect(voice.input).toMatchObject({
    ownerKey: target.ownerKey,
    environmentId: "goat2-mbp",
    threadId: "bot-session",
    label: "GOAT Bot",
    disabled: false,
  });
  await act(async () => chat.button("Start dictation")?.click());
  expect(voice.start).toHaveBeenCalledTimes(1);
  // Voice input reads the draft it starts from and commits the transcript through the box's setter.
  expect(voice.input?.readDraftMessage()).toBe("Check ");
  await act(async () => voice.input?.onChangeDraftMessage("Check the disks"));
  expect(chat.box()?.value).toBe("Check the disks");
  expect(voice.input?.readDraftMessage()).toBe("Check the disks");
  expect(chat.button("Send message")?.disabled).toBe(false);
});

it("swaps the toolbar for dictation while it records or transcribes, and blocks sending", async () => {
  const chat = await draw({ initial: "Hello" });
  voice.state = { phase: "recording", error: null, errorAction: null };
  await chat.rerender();
  expect(chat.button("Cancel dictation")).not.toBeNull();
  expect(chat.button("Finish dictation")).not.toBeNull();
  expect(chat.button("Send message")).toBeNull();
  expect(chat.button("Add to message")).toBeNull();
  expect(chat.box()?.readOnly).toBe(true);
  await act(async () => chat.button("Finish dictation")?.click());
  expect(voice.stop).toHaveBeenCalledTimes(1);

  voice.state = { phase: "transcribing", error: null, errorAction: null };
  await chat.rerender();
  expect(chat.button("Send message")).toBeNull();
  expect(chat.box()?.readOnly).toBe(true);

  voice.state = { phase: "idle", error: null, errorAction: null };
  await chat.rerender();
  expect(chat.button("Send message")?.disabled).toBe(false);
  expect(chat.button("Add to message")).not.toBeNull();
  expect(chat.box()?.readOnly).toBe(false);
});

it("leaves the mic out where the chat has nowhere to send or voice input is not available", async () => {
  const chat = await draw({ voice: null });
  expect(voice.input?.ownerKey).toBeNull();
  expect(chat.button("Start dictation")).toBeNull();
  expect(chat.button("Send message")).not.toBeNull();
  await unmount?.();
  voice.available = false;
  const offline = await draw();
  expect(offline.button("Start dictation")).toBeNull();
  expect(offline.controls()).toEqual([
    "Add to message",
    "Message GOAT Bot",
    menu.accessibilityLabel,
    "Start live voice",
  ]);
});
it("follows the Return setting and pastes copied GOAT context as text at the caret", async () => {
  preferences.enterBehavior = "newline";
  const chat = await draw({ initial: "Look at  please" });
  expect(editor.props?.enterBehavior).toBe("newline");
  const paste = {
    value: "Look at  please",
    eventCount: 1,
    text: "@report.pdf",
    selection: { start: 8, end: 8 },
    fragment: "goat-context",
    html: "",
  };
  await act(async () => editor.props?.onPasteContext?.(paste));
  expect(chat.box()?.value).toBe("Look at @report.pdf please");
  // While dictation holds the box, a paste changes nothing.
  voice.state = { phase: "recording", error: null, errorAction: null };
  await chat.rerender();
  await act(async () =>
    editor.props?.onPasteContext?.({ ...paste, value: "Look at @report.pdf please" }),
  );
  expect(chat.box()?.value).toBe("Look at @report.pdf please");
});

it("hands images pasted into the box to the chat's files while the box takes input, and deletes refused ones", async () => {
  editor.discarded.mockClear();
  const pasted = vi.fn();
  const chat = await draw({ initial: "Look", onPasteImages: pasted });
  await act(async () => editor.props?.onPasteImages?.(["file:///paste/one.png"]));
  expect(pasted).toHaveBeenCalledWith(["file:///paste/one.png"]);
  expect(editor.discarded).not.toHaveBeenCalled();
  // While dictation holds the box, a pasted image is not taken.
  voice.state = { phase: "recording", error: null, errorAction: null };
  await chat.rerender();
  await act(async () => editor.props?.onPasteImages?.(["file:///paste/two.png"]));
  expect(pasted).toHaveBeenCalledTimes(1);
  expect(editor.discarded).toHaveBeenLastCalledWith(["file:///paste/two.png"]);
  await unmount?.();
  voice.state = { phase: "idle", error: null, errorAction: null };
  // A chat that takes no messages now takes no pasted images either.
  await draw({ editable: false, onPasteImages: pasted });
  await act(async () => editor.props?.onPasteImages?.(["file:///paste/three.png"]));
  expect(pasted).toHaveBeenCalledTimes(1);
  expect(editor.discarded).toHaveBeenLastCalledWith(["file:///paste/three.png"]);
  await unmount?.();
  // A chat whose computer takes no files takes no pasted image; the editor's copy goes.
  await draw();
  await act(async () => editor.props?.onPasteImages?.(["file:///paste/four.png"]));
  expect(editor.discarded).toHaveBeenLastCalledWith(["file:///paste/four.png"]);
  expect(pasted).toHaveBeenCalledTimes(1);
});


// Bot chat triggers: `$` skills, `@` threads and machines, `/` commands, as in a coding thread's box.
const skill = (name: string, description: string, extra: Record<string, unknown> = {}) => ({
  name,
  description,
  path: `/skills/${name}/SKILL.md`,
  enabled: true,
  ...extra,
});
const triggerSources: GoatBotTriggerSources = {
  skills: [
    skill("dev-design", "UI design and frontend work"),
    skill("aside-jun", "Use Aside's signed-in browser"),
    skill("loop", "PABCD completion loops"),
    skill("agent-only", "Hidden from people", { userInvocable: false }),
  ] as GoatBotTriggerSources["skills"],
  threads: [
    {
      environmentId: EnvironmentId.make("goat2-mbp"),
      threadId: ThreadId.make("thr-main"),
      title: "고트2 메인스레드",
      updatedAt: "2026-12-05T10:00:00.000Z",
      machine: null,
    },
    {
      environmentId: EnvironmentId.make("mac-studio"),
      threadId: ThreadId.make("thr-review"),
      title: "Review lane",
      updatedAt: "2026-12-06T09:00:00.000Z",
      machine: "Mac Studio",
    },
  ],
  machines: [{ environmentId: EnvironmentId.make("mac-studio"), label: "Mac Studio" }],
  providerCommands: [
    { name: "review", description: "Review the current changes" },
    { name: "compact", description: "Compact the conversation" },
    { name: "status", description: "Show status" },
  ],
};
const tray = (container: HTMLElement) =>
  container.querySelector('[data-testid="goat-bot-suggest-tray"]');
const trayRows = (container: HTMLElement) =>
  [...(tray(container)?.querySelectorAll("button") ?? [])].map((node) =>
    node.getAttribute("aria-label"),
  );
async function typeIntoBox(value: string) {
  await act(async () => editor.props?.onFocus?.());
  await act(async () => editor.props?.onChangeText(value));
}

it("keeps the idle box a single clean row: no suggestion tray until a trigger is typed", async () => {
  const chat = await draw({ triggerSources, onOpenModelSettings: () => {} });
  await act(async () => editor.props?.onFocus?.());
  expect(tray(chat.container)).toBeNull();
  expect(chat.controls()).toEqual([
    "Add to message",
    "Message GOAT Bot",
    menu.accessibilityLabel,
    "Start dictation",
    "Start live voice",
  ]);
  await typeIntoBox("Check the disks on the studio");
  expect(tray(chat.container)).toBeNull();
  // A price is not a skill.
  await typeIntoBox("It costs $5");
  expect(tray(chat.container)).toBeNull();
});

it("opens the skills tray on $ and inserts $<skill> with one tap", async () => {
  const inputRef: RefObject<ComposerEditorHandle | null> = { current: null };
  const chat = await draw({ triggerSources, inputRef });
  await typeIntoBox("$");
  expect(trayRows(chat.container)).toEqual([
    "Insert $dev-design",
    "Insert $aside-jun",
    "Insert $loop",
  ]);
  await typeIntoBox("Please $de");
  expect(trayRows(chat.container)[0]).toBe("Insert $dev-design");
  await act(async () => chat.button("Insert $dev-design")?.click());
  expect(chat.box()?.value).toBe("Please $dev-design ");
  expect(tray(chat.container)).toBeNull();
  await act(async () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve())));
  expect(editor.handle.setSelection).toHaveBeenLastCalledWith({ start: 19, end: 19 });
  // The skill goes to the bot as the words typed.
  await act(async () => chat.button("Send message")?.click());
  expect(chat.sent).toHaveBeenCalledTimes(1);
});

it("opens the mention tray on @ with machines and threads first, inserting a reference the bot can read", async () => {
  const chat = await draw({ triggerSources });
  await typeIntoBox("Ask @");
  expect(trayRows(chat.container)).toEqual([
    "Mention machine Mac Studio",
    "Mention thread Review lane",
    "Mention thread 고트2 메인스레드",
  ]);
  await typeIntoBox("Ask @고트");
  expect(trayRows(chat.container)).toEqual(["Mention thread 고트2 메인스레드"]);
  await act(async () => chat.button("Mention thread 고트2 메인스레드")?.click());
  expect(chat.box()?.value).toBe("Ask [고트2 메인스레드](goat-thread://v1/thr-main) ");
  expect(tray(chat.container)).toBeNull();

  // Another machine's thread says where it lives; a machine goes in as @name.
  await typeIntoBox("Ask @rev");
  await act(async () => chat.button("Mention thread Review lane")?.click());
  expect(chat.box()?.value).toBe("Ask [Review lane](goat-thread://v1/thr-review) (on Mac Studio) ");
  await typeIntoBox("Run it on @mac");
  await act(async () => chat.button("Mention machine Mac Studio")?.click());
  expect(chat.box()?.value).toBe("Run it on @Mac-Studio ");
});

it("shows bot avatars in @ autocomplete and inserts @handle directly into the composer", async () => {
  const botSources: GoatBotTriggerSources = {
    ...triggerSources,
    bots: [
      { botId: "shuffle", name: "셔플", role: "member", avatar: "squircle", color: "wheat", purpose: "요약" },
      { botId: "main", name: "GOAT", role: "main", avatar: null, purpose: "Coordinator" },
    ],
  };
  const chat = await draw({ triggerSources: botSources });
  await typeIntoBox("@셔");
  expect(trayRows(chat.container)).toEqual(["Tag bot @셔플"]);
  expect(tray(chat.container)?.querySelector("[data-bot-avatar]")).not.toBeNull();
  await act(async () => chat.button("Tag bot @셔플")?.click());
  expect(chat.box()?.value).toBe("@셔플 ");
  expect(tray(chat.container)).toBeNull();
  // Caret sync or typing message words matching the bot's purpose must not reopen the tray.
  await act(async () => editor.props?.onSelectionChange?.({ start: 4, end: 4 }));
  expect(tray(chat.container)).toBeNull();
  await typeIntoBox("@셔플 요약");
  expect(tray(chat.container)).toBeNull();
  // Typing a fresh @ mention later in the message still opens the tray.
  await typeIntoBox("@셔플 요약 @");
  expect(tray(chat.container)).not.toBeNull();
});

it("lists bot commands on /, leaves coding-only ones out, and sends an unknown /command as plain text", async () => {
  const openModel = vi.fn();
  const chat = await draw({ triggerSources, onOpenModelSettings: openModel });
  await typeIntoBox("/");
  expect(trayRows(chat.container)).toEqual([
    "/model, Switch the bot's model",
    "Insert /review",
  ]);
  // /model opens the bot's model picker and leaves no text behind.
  await act(async () => chat.button("/model, Switch the bot's model")?.click());
  expect(openModel).toHaveBeenCalledTimes(1);
  expect(chat.box()?.value).toBe("");

  // A command the tray does not know closes it, and the message still sends as written.
  await typeIntoBox("/foo");
  expect(tray(chat.container)).toBeNull();
  expect(chat.button("Send message")?.disabled).toBe(false);
  await act(async () => editor.props?.onSubmit?.(false));
  expect(chat.sent).toHaveBeenCalledTimes(1);
  expect(chat.box()?.value).toBe("/foo");
});

it("shows no tray while the box is not focused, not editable, or no suggestions are offered", async () => {
  const chat = await draw({ triggerSources });
  await act(async () => editor.props?.onChangeText("$"));
  expect(tray(chat.container)).toBeNull();
  await act(async () => editor.props?.onFocus?.());
  expect(tray(chat.container)).not.toBeNull();
  await act(async () => editor.props?.onBlur?.());
  expect(tray(chat.container)).toBeNull();
  await unmount?.();
  const closed = await draw({ triggerSources, editable: false, initial: "$" });
  await act(async () => editor.props?.onFocus?.());
  expect(tray(closed.container)).toBeNull();
  await unmount?.();
  const plain = await draw({ initial: "$" });
  await act(async () => editor.props?.onFocus?.());
  expect(tray(plain.container)).toBeNull();
});


it("offers no suggestions for a selected range, and measures a selection in text replaced from outside", async () => {
  const chat = await draw({ triggerSources });
  await typeIntoBox("$");
  expect(tray(chat.container)).not.toBeNull();
  // Selecting the `$` is not typing a trigger.
  await act(async () => editor.props?.onSelectionChange?.({ start: 0, end: 1 }));
  expect(tray(chat.container)).toBeNull();
  await act(async () => editor.props?.onSelectionChange?.({ start: 1, end: 1 }));
  expect(tray(chat.container)).not.toBeNull();

  // Dictation replaces the box's text; a caret placed after `$lo` in it opens the skills.
  await act(async () => voice.input?.onChangeDraftMessage("Hey $lo there"));
  expect(tray(chat.container)).toBeNull();
  await act(async () => editor.props?.onSelectionChange?.({ start: 7, end: 7 }));
  expect(trayRows(chat.container)).toEqual(["Insert $loop"]);
  await act(async () => chat.button("Insert $loop")?.click());
  expect(chat.box()?.value).toBe("Hey $loop there");
});

it("keeps caret tracking on repeated selection moves after external text replacement and opens / right after sending text ending in / (P1-12)", async () => {
  const chat = await draw({ triggerSources, onOpenModelSettings: () => {} });
  // Emit text from the box, then replace text externally (dictation / starter draft).
  await typeIntoBox("$");
  await act(async () => voice.input?.onChangeDraftMessage("Hey $dev-d and $lo"));
  // First selection move places caret after `$dev-d`.
  await act(async () => editor.props?.onSelectionChange?.({ start: 10, end: 10 }));
  expect(trayRows(chat.container)).toEqual(["Insert $dev-design"]);
  // Second selection move in the same externally replaced text must not snap caret to the end (`$lo`).
  await act(async () => editor.props?.onSelectionChange?.({ start: 10, end: 10 }));
  expect(trayRows(chat.container)).toEqual(["Insert $dev-design"]);
  await act(async () => editor.props?.onSelectionChange?.({ start: 2, end: 2 }));
  expect(tray(chat.container)).toBeNull();
  await act(async () => editor.props?.onSelectionChange?.({ start: 10, end: 10 }));
  expect(trayRows(chat.container)).toEqual(["Insert $dev-design"]);

  // Type a message ending in "/", then clear externally as onSend does, then type "/".
  await typeIntoBox("check /");
  await act(async () => voice.input?.onChangeDraftMessage(""));
  expect(chat.box()?.value).toBe("");
  await act(async () => editor.props?.onChangeText("/"));
  expect(trayRows(chat.container)).toEqual([
    "/model, Switch the bot's model",
    "Insert /review",
  ]);

  // A selection event arriving in the same turn as onChangeText (before commit) measures in the emitted text.
  await act(async () => {
    editor.props?.onChangeText("Hi $dev-d and $lo");
    editor.props?.onSelectionChange?.({ start: 9, end: 9 });
  });
  expect(trayRows(chat.container)).toEqual(["Insert $dev-design"]);
});

it("keeps Stop reachable during voice dictation and blocks Return submit during the post-stop guard", async () => {
  const onStop = vi.fn();
  const chat = await draw({
    turnStop: {
      showStop: true,
      disabled: false,
      pending: false,
      replacementBlocked: false,
      onStop,
    },
  });
  // While recording (showsSend === false), Stop remains visible in the dictation toolbar.
  voice.state = { phase: "recording", error: null, errorAction: null };
  await chat.rerender();
  const stopBtn = chat.button("Stop GOAT Bot's current turn");
  expect(stopBtn).not.toBeNull();
  await act(async () => stopBtn?.click());
  expect(onStop).toHaveBeenCalledTimes(1);
  await unmount?.();

  // During the 500ms post-stop tap guard, both Send and hardware Return onSubmit are blocked.
  voice.state = { phase: "idle", error: null, errorAction: null };
  const guarded = await draw({
    initial: "Follow-up",
    turnStop: {
      showStop: false,
      disabled: true,
      pending: false,
      replacementBlocked: true,
      onStop,
    },
  });
  expect(guarded.button("Send message")?.disabled).toBe(true);
  expect(editor.props?.onSubmit).toBeUndefined();
});

it("reopens the @ bot tray after picking a bot and then clearing externally or backspacing to @", async () => {
  const botSources: GoatBotTriggerSources = {
    ...triggerSources,
    bots: [
      { botId: "b-shuffle", name: "셔플", role: "member", avatar: "squircle", color: "wheat", purpose: "Briefings" },
      { botId: "b-new", name: "New-bot", role: "member", avatar: "cloud", color: "ember", purpose: "Reviews" },
    ],
  };
  const chat = await draw({ triggerSources: botSources });
  await typeIntoBox("@");
  expect(trayRows(chat.container)).toContain("Tag bot @셔플");

  // Pick @셔플 -> tray closes cleanly.
  await act(async () => chat.button("Tag bot @셔플")?.click());
  expect(chat.box()?.value).toBe("@셔플 ");
  expect(tray(chat.container)).toBeNull();

  // Backspace back to "@" -> tray must reopen.
  await act(async () => editor.props?.onChangeText("@"));
  expect(trayRows(chat.container)).toContain("Tag bot @셔플");

  // Pick again, then clear draft externally (e.g. switching chat tab or sending) while staying focused.
  await act(async () => chat.button("Tag bot @셔플")?.click());
  expect(tray(chat.container)).toBeNull();
  await act(async () => voice.input?.onChangeDraftMessage(""));
  expect(chat.box()?.value).toBe("");

  // Typing "@" again at index 0 must reopen the bot tray.
  await act(async () => editor.props?.onChangeText("@"));
  expect(trayRows(chat.container)).toContain("Tag bot @셔플");
});

it("keeps one primary slot and the typed draft while a live call owns the microphone", async () => {
  const chat = await draw();
  expect(chat.button("Send message")).toBeNull();
  const live = chat.button("Start live voice");
  expect(live?.disabled).toBe(false);
  await act(async () => live?.click());
  expect(chat.button("Open live voice")).not.toBeNull();
  await act(async () => changeLiveCall({ confirmed: true, expanded: false }));
  await typeIntoBox("Still typing");
  expect(chat.button("Open live voice")).toBeNull();
  expect(chat.box()?.value).toBe("Still typing");
  expect(chat.box()?.readOnly).toBe(false);
  await act(async () => chat.button("Send message")?.click());
  expect(chat.sent).toHaveBeenCalledOnce();
});
