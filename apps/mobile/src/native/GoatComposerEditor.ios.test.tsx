import { act, useLayoutEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { formatComposerContextReference } from "@goat2/shared/composerContextReferences";
import type { ComposerContextId } from "@goat2/contracts";

interface Selection {
  readonly start: number;
  readonly end: number;
}
interface NativeEvent {
  readonly value: string;
  readonly selection: Selection;
  readonly eventCount: number;
  readonly trailingInlineSource?: string | null;
  readonly replaceRevision?: number;
}
interface Document {
  readonly value: string;
  readonly selection: Selection | null;
  readonly tokensJson: string;
  readonly mostRecentEventCount: number;
  readonly isNativeEcho: boolean;
  readonly replaceRevision?: number;
  readonly replaceBase?: string | null;
}

// Mirrors how GoatComposerEditorView.swift accepts controlled payloads: it keeps its own text,
// rejects stale revisions and echoes, and records each text or caret write JS asks for. Native-only
// writes (typing attributes, chip redraws, marked text) are out of this test's reach.
const native = vi.hoisted(() => ({
  value: "",
  selection: { start: 0, end: 0 },
  eventCount: 0,
  replaceRevision: 0,
  tokensJson: "[]",
  writes: [] as string[],
  onChange: null as ((event: { nativeEvent: NativeEvent }) => void) | null,
  onSelection: null as ((event: { nativeEvent: NativeEvent }) => void) | null,
}));

function FakeNativeComposer(props: {
  readonly controlledDocumentJson: string;
  readonly onComposerChange: (event: { nativeEvent: NativeEvent }) => void;
  readonly onComposerSelectionChange: (event: { nativeEvent: NativeEvent }) => void;
}) {
  useLayoutEffect(() => {
    native.onChange = props.onComposerChange;
    native.onSelection = props.onComposerSelectionChange;
  });
  useLayoutEffect(() => {
    const document = JSON.parse(props.controlledDocumentJson) as Document;
    // A new replacement (Send clearing the box) wins over native events JS has not seen yet.
    const replaceRevision = document.replaceRevision ?? native.replaceRevision;
    const replacing = replaceRevision !== native.replaceRevision;
    if (!replacing) {
      if (document.mostRecentEventCount < native.eventCount) return;
      if (document.isNativeEcho && document.value !== native.value) return;
    }
    native.replaceRevision = replaceRevision;
    // Typing appended after what JS last saw survives the replacement and is reported again.
    const base = replacing ? document.replaceBase : null;
    if (typeof base === "string" && native.value.length > base.length && native.value.startsWith(base)) {
      const kept = document.value + native.value.slice(base.length);
      native.writes.push("text:" + kept);
      native.tokensJson = document.tokensJson;
      const event = nativeEdit(kept, kept.length);
      queueMicrotask(() => native.onChange?.({ nativeEvent: event }));
      return;
    }
    // Native rebuilds when a chip's presentation changes, not when typing only shifts its offsets.
    const tokensChanged =
      chipPresentation(document.tokensJson) !== chipPresentation(native.tokensJson);
    native.tokensJson = document.tokensJson;
    if (tokensChanged || document.value !== native.value) {
      native.writes.push("text:" + document.value);
      native.value = document.value;
    }
    const selection = document.selection;
    if (
      selection &&
      (selection.start !== native.selection.start || selection.end !== native.selection.end)
    ) {
      native.writes.push("selection:" + selection.start + "-" + selection.end);
      native.selection = selection;
    }
  }, [props.controlledDocumentJson]);
  return null;
}

function chipPresentation(tokensJson: string) {
  const tokens = JSON.parse(tokensJson) as Array<Record<string, unknown>>;
  return JSON.stringify(
    tokens.map(({ start: _start, end: _end, ...presentation }) => presentation),
  );
}

vi.hoisted(() =>
  Object.assign(globalThis, {
    __DEV__: true,
    expo: {
      EventEmitter: class {
        readonly native = true;
      },
    },
  }),
);
vi.mock("expo", () => ({
  requireNativeView: () => FakeNativeComposer,
  requireNativeModule: vi.fn(),
  requireOptionalNativeModule: vi.fn(),
}));
vi.mock("react-native", () => ({
  Alert: { alert: vi.fn() },
  StyleSheet: { flatten: (style: unknown) => style ?? {} },
}));
vi.mock("expo-crypto", () => ({
  getRandomBytes: (length: number) => new Uint8Array(length),
  digest: async () => new Uint8Array(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));
vi.mock("expo-secure-store", () => ({ AFTER_FIRST_UNLOCK: "afterFirstUnlock" }));
vi.mock("expo-constants", () => ({ default: {} }));
vi.mock("expo-modules-core", () => ({
  EventEmitter: class {
    readonly native = true;
  },
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: vi.fn() }));
vi.mock("../state/queries", () => ({}));
vi.mock("../state/use-composer-drafts", () => ({}));
vi.mock("../state/server", () => ({ serverEnvironment: {}, environmentServerConfigsAtom: {} }));
vi.mock("../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../lib/nativeComposerTheme", () => ({
  createNativeComposerTheme: () => ({ text: "#000000", placeholder: "#888888" }),
}));
vi.mock("../lib/contextChipIconSource", () => ({ contextChipIconUri: () => null }));
vi.mock("../features/settings/appearance/useScaledTextRole", () => ({
  useComposerTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));

import { ComposerEditor } from "./GoatComposerEditor.ios";
import {
  rememberComposerDraftSelection,
  useComposerDraftSelection,
} from "../state/composerDraftSelection";
import { resolveComposerMenuSelection } from "../features/threads/use-composer-command-menu";

function nativeEdit(value: string, caret: number) {
  native.value = value;
  native.selection = { start: caret, end: caret };
  native.eventCount += 1;
  return {
    value,
    selection: native.selection,
    eventCount: native.eventCount,
    replaceRevision: native.replaceRevision,
  };
}

// Each keystroke: the iOS Korean keyboard deletes the composing syllable, then inserts the next.
const KEYSTROKES: ReadonlyArray<ReadonlyArray<string>> = [
  ["ㅇ"],
  ["", "오"],
  ["", "옥"],
  ["", "오기"],
  ["오기 "],
  ["오기 ㅈ"],
  ["오기 ", "오기 저"],
  ["오기 ", "오기 전"],
];

const DRAFT_KEY = "draft:korean";
const IMAGE_CONTEXT = {
  version: 1 as const,
  records: [
    {
      version: 1 as const,
      kind: "image" as const,
      contextId: "att-1" as ComposerContextId,
      label: "IMG_0001.jpg",
      attachmentId: "att-1",
      name: "IMG_0001.jpg",
      mimeType: "image/jpeg",
      sizeBytes: 1024,
    },
  ],
};

const draft = { text: "" };

function Host({ initial }: { readonly initial: string }) {
  const [value, setValue] = useState(initial);
  const [local, setLocal] = useState({ ownerKey: DRAFT_KEY, start: 0, end: 0 });
  const inserted = useComposerDraftSelection(DRAFT_KEY, value);
  const selection = resolveComposerMenuSelection({
    draftMessage: value,
    ownerKey: DRAFT_KEY,
    inserted,
    local,
  });
  return (
    <ComposerEditor
      value={value}
      selection={selection}
      context={IMAGE_CONTEXT}
      onChangeText={(next) => {
        draft.text = next;
        setValue(next);
      }}
      onSelectionChange={(next) => {
        // ComposerEditor remembers each caret against the draft store's text, as here.
        rememberComposerDraftSelection(DRAFT_KEY, draft.text, next);
        setLocal({ ownerKey: DRAFT_KEY, ...next });
      }}
    />
  );
}

it("sends a model mention to the native editor as a chip with its exact source", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const text = "Ask model:codex/gpt-5.5 now";
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.tokensJson = "[]";
  draft.text = text;
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(<Host initial={text} />));
    expect(JSON.parse(native.tokensJson)).toContainEqual(
      expect.objectContaining({
        type: "model",
        source: "model:codex/gpt-5.5",
        label: "codex/gpt-5.5",
      }),
    );
  } finally {
    await act(async () => root.unmount());
  }
});

it.each([{ batched: false }, { batched: true }])(
  "keeps the Undo chip and leaves raw text plain after Redo (batched: $batched)",
  async ({ batched }) => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const prefix = "👋 ";
    const source = "@README.md";
    const text = prefix + source;
    const initial = text + " ";
    native.value = "";
    native.selection = { start: 0, end: 0 };
    native.eventCount = 0;
    native.tokensJson = "[]";
    draft.text = initial;
    const root = createRoot(document.createElement("div"));
    const edit = (value: string, nativeTokens: string, trailingInlineSource?: string | null) => {
      native.tokensJson = nativeTokens;
      native.onChange?.({
        nativeEvent: {
          ...nativeEdit(value, value.length),
          ...(trailingInlineSource === undefined ? {} : { trailingInlineSource }),
        },
      });
    };

    try {
      await act(async () => root.render(<Host initial={initial} />));
      const confirmed = native.tokensJson;
      expect(JSON.parse(confirmed)).toEqual([
        expect.objectContaining({ source, start: prefix.length, end: text.length }),
      ]);
      // Older native builds omit the field when Backspace removes the confirming space.
      await act(async () => edit(text, confirmed));
      expect(native.tokensJson).toBe(confirmed);
      await act(async () => edit(prefix, "[]")); // Cut the trailing chip.
      native.writes = [];
      // UIKit restores the attachment before the callback.
      await act(async () => edit(text, confirmed, source));
      expect(native.tokensJson).toBe(confirmed);
      expect(native.writes).toEqual([]);
      expect(native.selection).toEqual({ start: text.length, end: text.length });

      native.writes = [];
      if (batched) {
        await act(async () => {
          edit(prefix, "[]", null); // Redo.
          edit(text, "[]", null); // Raw input before React commits the intermediate draft.
        });
      } else {
        await act(async () => edit(prefix, "[]"));
        await act(async () => edit(text, "[]"));
      }
      expect(native.tokensJson).toBe("[]");
      expect(native.writes).toEqual([]);
      expect(native.selection).toEqual({ start: text.length, end: text.length });
    } finally {
      await act(async () => root.unmount());
    }
  },
);

async function typeKorean(
  prefix: string,
  suffix: string,
  { batched, caretEvents }: { readonly batched: boolean; readonly caretEvents: boolean },
) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = prefix + suffix;
  native.selection = { start: prefix.length, end: prefix.length };
  native.eventCount = 0;
  native.tokensJson = "[]";
  // Attaching a photo inserts its chip and remembers the caret after it.
  draft.text = prefix + suffix;
  rememberComposerDraftSelection(DRAFT_KEY, prefix + suffix, {
    start: prefix.length,
    end: prefix.length,
  });
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Host initial={prefix + suffix} />));
  native.writes = [];
  for (const keystroke of KEYSTROKES) {
    // Each step edits native state and returns the event it emits.
    const steps = keystroke.flatMap((value) => {
      const change = () => ({
        kind: "change" as const,
        ...nativeEdit(prefix + value + suffix, prefix.length + value.length),
      });
      if (!caretEvents) return [change];
      const caret = () => {
        native.eventCount += 1;
        const { value: current, selection } = native;
        return {
          kind: "selection" as const,
          value: current,
          selection,
          eventCount: native.eventCount,
        };
      };
      return [change, caret];
    });
    const deliver = (event: ReturnType<(typeof steps)[number]>) =>
      (event.kind === "change" ? native.onChange : native.onSelection)?.({ nativeEvent: event });
    if (batched) {
      // The keyboard's delete and insert both land natively before JS handles either event.
      const events = steps.map((step) => step());
      await act(async () => {
        for (const event of events) deliver(event);
      });
    } else {
      // JS renders, and its payload reaches native, between the delete and the insert.
      for (const step of steps) {
        await act(async () => deliver(step()));
      }
    }
  }
  const result = { value: native.value, writes: native.writes };
  await act(async () => root.unmount());
  return result;
}

const CHIP = formatComposerContextReference({
  kind: "image",
  contextId: "att-1" as ComposerContextId,
  label: "IMG_0001.jpg",
});
const SECOND_CHIP = formatComposerContextReference({
  kind: "image",
  contextId: "att-2" as ComposerContextId,
  label: "IMG_0002.jpg",
});

const CASES = [
  { place: "in plain text", prefix: "", suffix: "" },
  { place: "after an image chip", prefix: CHIP + " ", suffix: "" },
  { place: "before an image chip", prefix: "", suffix: " " + CHIP },
  { place: "between image chips", prefix: CHIP + " ", suffix: " " + SECOND_CHIP },
].flatMap((placement) =>
  [
    { delivery: "batched", batched: true, caretEvents: false },
    { delivery: "one render per event", batched: false, caretEvents: false },
    { delivery: "batched, caret events", batched: true, caretEvents: true },
    { delivery: "one render per event, caret events", batched: false, caretEvents: true },
  ].map((delivery) => ({ ...placement, ...delivery })),
);

it.each(CASES)(
  "JS asks native for no text or caret writes while Korean composes $place ($delivery)",
  async ({ prefix, suffix, ...delivery }) => {
    expect(await typeKorean(prefix, suffix, delivery)).toEqual({
      value: prefix + "오기 전" + suffix,
      writes: [],
    });
  },
);

it("renders a recovered response whose source is missing as its existing neutral chip", async () => {
  const { EnvironmentId, ThreadId, MessageId, TurnItemId, ComposerContextId } =
    await import("@goat2/contracts");
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const reply = {
    version: 1 as const,
    kind: "response" as const,
    contextId: ComposerContextId.make("response_answer"),
    label: "Done",
    citation: {
      version: 1 as const,
      environmentId: EnvironmentId.make("env"),
      threadId: ThreadId.make("missing-thread"),
      messageId: MessageId.make("answer"),
      text: "Done",
      start: 0,
      end: 4,
      prefix: "",
      suffix: "",
    },
    itemId: TurnItemId.make("item"),
  };
  const text = `${formatComposerContextReference(reply)} original`;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.writes = [];
  native.tokensJson = "[]";
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(
        <ComposerEditor
          value={text}
          context={{ version: 1, records: [reply] }}
          onChangeText={() => {}}
        />,
      ),
    );
    expect(JSON.parse(native.tokensJson)).toContainEqual(
      expect.objectContaining({
        type: "context",
        source: formatComposerContextReference(reply),
        label: "Done",
      }),
    );
  } finally {
    await act(async () => root.unmount());
  }
});


// GOAT Bot's composer passes no controlled selection and clears the box itself on Send. While the
// app is busy (a reply streaming), the last keystrokes and the Send tap reach React in one batch.
function SentBox({ sendRef }: { readonly sendRef: { current: (() => void) | null } }) {
  const [box, setBox] = useState({ text: "", sent: 0 });
  sendRef.current = () => setBox((current) => ({ text: "", sent: current.sent + 1 }));
  return (
    <ComposerEditor
      value={box.text}
      replaceRevision={box.sent}
      onChangeText={(text) => setBox((current) => ({ ...current, text }))}
      onSelectionChange={() => {}}
    />
  );
}

async function sendAfterTyping(
  steps: (box: { readonly type: (value: string) => void; readonly send: () => void }) => Promise<void>,
) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.replaceRevision = 0;
  native.tokensJson = "[]";
  native.writes = [];
  const sendRef = { current: null as (() => void) | null };
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<SentBox sendRef={sendRef} />));
  try {
    await steps({
      type: (value) => native.onChange?.({ nativeEvent: nativeEdit(value, value.length) }),
      send: () => sendRef.current?.(),
    });
    return native.value;
  } finally {
    await act(async () => root.unmount());
  }
}

it("clears the box on Send when the first keystroke and Send arrive together", async () => {
  expect(
    await sendAfterTyping(async (box) => {
      await act(async () => {
        box.type("k");
        box.send();
      });
    }),
  ).toBe("");
});

it("clears a short Korean message whose keyboard delete passed through an empty box", async () => {
  // ㄴ, then the keyboard deletes the syllable (an empty box) and inserts 네, then Send.
  expect(
    await sendAfterTyping(async (box) => {
      await act(async () => box.type("ㄴ"));
      await act(async () => {
        box.type("");
        box.type("네");
        box.send();
      });
    }),
  ).toBe("");
});

it("clears the second message when it is typed and sent in one batch after the first", async () => {
  expect(
    await sendAfterTyping(async (box) => {
      await act(async () => box.type("first"));
      await act(async () => box.send());
      await act(async () => {
        box.type("o");
        box.type("ok");
        box.send();
      });
    }),
  ).toBe("");
});


// A parent that falls behind native: while held, it does not take the editor's edits yet, so its
// renders show an older value, as a busy JS thread can.
function LaggingSentBox({
  sendRef,
  holdRef,
}: {
  readonly sendRef: { current: (() => void) | null };
  readonly holdRef: { current: boolean };
}) {
  const [box, setBox] = useState({ text: "", sent: 0 });
  sendRef.current = () => setBox((current) => ({ text: "", sent: current.sent + 1 }));
  return (
    <ComposerEditor
      value={box.text}
      replaceRevision={box.sent}
      onChangeText={(text) => {
        if (!holdRef.current) setBox((current) => ({ ...current, text }));
      }}
      onSelectionChange={() => {}}
    />
  );
}

async function afterSendWithLaggingParent(
  steps: (box: {
    readonly type: (value: string) => void;
    readonly send: () => void;
    readonly hold: (held: boolean) => void;
  }) => Promise<void>,
) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.replaceRevision = 0;
  native.tokensJson = "[]";
  native.writes = [];
  const sendRef = { current: null as (() => void) | null };
  const holdRef = { current: false };
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<LaggingSentBox sendRef={sendRef} holdRef={holdRef} />));
  try {
    await steps({
      type: (value) => native.onChange?.({ nativeEvent: nativeEdit(value, value.length) }),
      send: () => sendRef.current?.(),
      hold: (held) => {
        holdRef.current = held;
      },
    });
    return native.value;
  } finally {
    await act(async () => root.unmount());
  }
}

it("keeps a keystroke typed after Send when a stale render still shows the cleared box", async () => {
  expect(
    await afterSendWithLaggingParent(async (box) => {
      await act(async () => box.type("first"));
      await act(async () => box.send());
      box.hold(true);
      await act(async () => box.type("b"));
    }),
  ).toBe("b");
});

it("keeps a keystroke when the box returns to the replaced text and React falls behind", async () => {
  expect(
    await afterSendWithLaggingParent(async (box) => {
      await act(async () => box.type("first"));
      await act(async () => box.send());
      await act(async () => box.type("a"));
      await act(async () => box.type(""));
      box.hold(true);
      await act(async () => box.type("b"));
    }),
  ).toBe("b");
});


// The real-device report: Korean text typed, Send tapped, and a caret or keyboard callback that native
// raised just before the clear reaches React only after it. The Send button turned grey (React's
// text was empty) while the native box kept the sent words.
function ObservedSentBox({
  sendRef,
  textRef,
  keepsTyping = true,
}: {
  readonly sendRef: { current: (() => void) | null };
  readonly textRef: { current: string };
  readonly keepsTyping?: boolean;
}) {
  const [box, setBox] = useState({ text: "", sent: 0 });
  sendRef.current = () => setBox((current) => ({ text: "", sent: current.sent + 1 }));
  textRef.current = box.text;
  return (
    <ComposerEditor
      value={box.text}
      replaceRevision={box.sent}
      replaceKeepsTyping={keepsTyping}
      onChangeText={(text) => setBox((current) => ({ ...current, text }))}
      onSelectionChange={() => {}}
    />
  );
}

it("clears the native box on Send while a native caret event is still on its way to React", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.replaceRevision = 0;
  native.tokensJson = "[]";
  native.writes = [];
  const sendRef = { current: null as (() => void) | null };
  const textRef = { current: "" };
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<ObservedSentBox sendRef={sendRef} textRef={textRef} />));
  try {
    const sent = "됐다 너한태 내가 뭘바라겠냐";
    await act(async () => native.onChange?.({ nativeEvent: nativeEdit(sent, sent.length) }));
    // Native has raised this caret event; React has not handled it yet.
    const inFlight = nativeEdit(sent, sent.length);
    await act(async () => sendRef.current?.());
    expect(native.value).toBe("");
    await act(async () => native.onSelection?.({ nativeEvent: inFlight }));
    expect(textRef.current).toBe("");
    expect(native.value).toBe("");
    // The next word typed after the clear still reaches React.
    await act(async () => native.onChange?.({ nativeEvent: nativeEdit("네", 1) }));
    expect(textRef.current).toBe("네");
    expect(native.value).toBe("네");
  } finally {
    await act(async () => root.unmount());
  }
});
it("keeps a word typed after Send that React never saw, and drops the sent text", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.replaceRevision = 0;
  native.tokensJson = "[]";
  native.writes = [];
  const sendRef = { current: null as (() => void) | null };
  const textRef = { current: "" };
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<ObservedSentBox sendRef={sendRef} textRef={textRef} />));
  try {
    await act(async () => native.onChange?.({ nativeEvent: nativeEdit("보냈다", 3) }));
    // Typed in native after Send was tapped; its event reaches React after the clear.
    const inFlight = nativeEdit("보냈다 다음", 6);
    await act(async () => sendRef.current?.());
    await act(async () => native.onChange?.({ nativeEvent: inFlight }));
    expect(native.value).toBe(" 다음");
    expect(textRef.current).toBe(" 다음");
  } finally {
    await act(async () => root.unmount());
  }
});
it("hands the box to another owner without the old owner's unreported typing", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.replaceRevision = 0;
  native.tokensJson = "[]";
  native.writes = [];
  const sendRef = { current: null as (() => void) | null };
  const textRef = { current: "" };
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(<ObservedSentBox sendRef={sendRef} textRef={textRef} keepsTyping={false} />),
  );
  try {
    await act(async () => native.onChange?.({ nativeEvent: nativeEdit("scout draft", 11) }));
    const inFlight = nativeEdit("scout draft more", 16);
    // Switching bot replaces the box outright.
    await act(async () => sendRef.current?.());
    await act(async () => native.onChange?.({ nativeEvent: inFlight }));
    expect(native.value).toBe("");
    expect(textRef.current).toBe("");
  } finally {
    await act(async () => root.unmount());
  }
});

it("emits bot avatar chip tokens for @bot mentions instead of generic file mention icons and preserves trailing bot chips", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  native.value = "";
  native.selection = { start: 0, end: 0 };
  native.eventCount = 0;
  native.replaceRevision = 0;
  native.tokensJson = "[]";
  native.writes = [];
  const botMentions = [
    { botId: "main", handle: "GOAT", name: "GOAT", role: "main" as const, avatar: null },
    {
      botId: "shuffle",
      handle: "셔플",
      name: "셔플",
      role: "member" as const,
      avatar: "squircle",
      color: "wheat",
    },
  ];
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(
      <ComposerEditor
        value="근데 태그 @셔플 @GOAT @src/App.tsx "
        botMentions={botMentions}
        onChangeText={() => {}}
      />,
    ),
  );
  try {
    const parsed = JSON.parse(native.tokensJson) as Array<Record<string, unknown>>;
    expect(parsed).toHaveLength(3);
    expect(parsed[0]).toMatchObject({
      type: "bot",
      source: "@셔플",
      label: "@셔플",
      iconUri: null,
      tintsIcon: false,
      botAvatar: {
        kind: "vector",
        bodyFill: "#D6A23F",
      },
    });
    expect(parsed[1]).toMatchObject({
      type: "bot",
      source: "@GOAT",
      label: "@GOAT",
      iconUri: null,
      tintsIcon: false,
      botAvatar: {
        kind: "vector",
        viewBox: [2, 2, 20, 20],
      },
    });
    // Non-bot file mentions still render as normal mention chips.
    expect(parsed[2]).toMatchObject({
      type: "mention",
      source: "@src/App.tsx",
      label: "App.tsx",
    });
    expect(parsed[2]?.botAvatar).toBeUndefined();
  } finally {
    await act(async () => root.unmount());
  }
});
