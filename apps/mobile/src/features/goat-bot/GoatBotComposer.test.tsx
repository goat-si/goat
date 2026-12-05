// @vitest-environment jsdom
import { EnvironmentId, ProviderDriverKind, ThreadId } from "@goat/contracts";
import type { VoiceInputState } from "@goat/client-runtime/voice-input";
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

import type { DraftComposerAttachment } from "../../lib/composerImages";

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
const inputCallbacks = vi.hoisted(() => ({
  onContentSizeChange: null as
    | null
    | ((event: { nativeEvent: { contentSize: { width: number; height: number } } }) => void),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  I18nManager: { isRTL: false },
  Linking: { openSettings: async () => {} },
  ActivityIndicator: () => <span data-busy />,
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
      <button aria-label={props.accessibilityLabel} disabled={props.disabled} onClick={props.onPress}>
        {props.children}
      </button>
    ),
  TextInput: (props: {
    accessibilityLabel?: string;
    value?: string;
    editable?: boolean;
    multiline?: boolean;
    onChangeText?: (text: string) => void;
    onContentSizeChange?: (event: {
      nativeEvent: { contentSize: { width: number; height: number } };
    }) => void;
  }) => {
    inputCallbacks.onContentSizeChange = props.onContentSizeChange ?? null;
    return (
      <input
        aria-label={props.accessibilityLabel}
        data-multiline={String(props.multiline)}
        value={props.value ?? ""}
        readOnly={props.editable === false}
        onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
      />
    );
  },
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain };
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
    <button aria-label={props.accessibilityLabel} disabled={props.disabled} onClick={props.onPress} />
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
}));
vi.mock("../../lib/mobileTheme", () => ({ themeColorWithAlpha: () => "#000" }));
vi.mock("./GoatBotComposerAttachments", () => ({
  GoatBotAttachmentStrip: () => <div data-testid="attachment-strip" />,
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

import { GoatBotComposer } from "./GoatBotComposer";
import type { GoatBotVoiceTarget } from "./useGoatBotDictation";

const target: GoatBotVoiceTarget = {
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
  voice.state = { phase: "idle", error: null, errorAction: null };
  voice.available = true;
  voice.input = null;
  voice.start.mockReset();
  voice.stop.mockReset();
  voice.cancel.mockReset();
  inputCallbacks.onContentSizeChange = null;
});

async function draw(
  options: {
    voice?: GoatBotVoiceTarget | null;
    initial?: string;
    attachments?: ReadonlyArray<DraftComposerAttachment>;
  } = {},
) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  const sent = vi.fn();
  let currentAttachments = options.attachments ?? [];
  let rerender: (next?: { attachments?: ReadonlyArray<DraftComposerAttachment> }) => Promise<void> =
    async () => {};
  function Chat(props: { attachments: ReadonlyArray<DraftComposerAttachment> }) {
    const [text, setText] = useState(options.initial ?? "");
    return (
      <GoatBotComposer
        title="GOAT Bot"
        inputRef={{ current: null }}
        text={text}
        onChangeText={setText}
        editable
        canSend={text.trim().length > 0 || props.attachments.length > 0}
        onSend={sent}
        plus={<button aria-label="Add to message" />}
        modelMenu={menu}
        voice={options.voice === undefined ? target : options.voice}
        attachments={props.attachments}
        environmentId={null}
        onRemoveAttachment={() => {}}
        paddingStyle={undefined}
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
  const box = () => container.querySelector<HTMLInputElement>('input[aria-label="Message GOAT Bot"]');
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
    "Send message",
  ]);
  expect(chat.box()?.getAttribute("data-multiline")).toBe("true");
  expect(chat.modelButton()?.getAttribute("data-icon-only")).toBe("true");
  expect(chat.button("Send message")?.disabled).toBe(true);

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
    inputCallbacks.onContentSizeChange?.({
      nativeEvent: { contentSize: { width: 160, height: 44 } },
    });
  });
  expect(chat.modelButton()?.getAttribute("data-icon-only")).toBe("false");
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
    "Send message",
  ]);
});
