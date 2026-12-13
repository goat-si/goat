import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => {
  const focusedOwners = new Set<string>();
  const setOwnerFocused = (key: string, focused: boolean) => {
    if (focused) focusedOwners.add(key);
    else focusedOwners.delete(key);
  };
  return {
    focusedOwners,
    setOwnerFocused,
    start: vi.fn(),
    stop: vi.fn(),
    phase: "idle" as "idle" | "recording" | "transcribing",
  };
});

vi.mock("@react-navigation/native", () => ({
  useFocusEffect: (callback: () => void | (() => void)) => useEffect(callback, [callback]),
}));
vi.mock("./VoiceInputProvider", () => ({
  useGlobalVoiceInput: () => ({
    isAvailable: true,
    isAvailableForEnvironment: () => true,
    state: { phase: harness.phase, error: null, errorAction: null },
    audioLevels: [],
    elapsedSeconds: 0,
    isBusy: harness.phase !== "idle",
    ownerKey: harness.phase !== "idle" ? "editor" : null,
    label: null,
    focusedOwners: harness.focusedOwners,
    setOwnerFocused: harness.setOwnerFocused,
    session: { start: harness.start },
    stop: harness.stop,
    cancel: () => {},
  }),
}));

import { useVoiceInputController } from "./useVoiceInputController";

function Composer(props: { readonly hidden: boolean }) {
  useVoiceInputController({
    ownerKey: "thread-1",
    label: "Thread",
    readDraftMessage: () => "",
    subscribeToDraftChanges: () => () => {},
    selection: { start: 0, end: 0 },
    hidden: props.hidden,
    onChangeDraftMessage: () => {},
    onChangeSelection: () => {},
  });
  return null;
}

function setup() {
  harness.focusedOwners.clear();
  const root = createRoot(document.createElement("div"));
  return {
    isFocused: () => harness.focusedOwners.has("thread-1"),
    render: (hidden: boolean) => act(() => root.render(<Composer hidden={hidden} />)),
    [Symbol.dispose]: () => {
      act(() => root.unmount());
      harness.focusedOwners.clear();
    },
  };
}

// GlobalVoiceInputControl hides its dictation pill while the recording owner is focused, so a
// composer that stays mounted under display: none (e.g. behind an agent question) must unfocus.
it("unfocuses a hidden composer so the global dictation controls can show", () => {
  using voice = setup();

  voice.render(false);
  expect(voice.isFocused()).toBe(true);

  voice.render(true);
  expect(voice.isFocused()).toBe(false);

  voice.render(false);
  expect(voice.isFocused()).toBe(true);
});

it("keeps the editor and Send available during Live while reserving the dictation microphone", async () => {
  const { openLiveCall, changeLiveCall, endLiveCall } = await import("../../state/liveCall");
  const { ThreadId, EnvironmentId } = await import("@goat2/contracts");
  const root = createRoot(document.createElement("div"));
  const commit = vi.fn();
  const read = vi.fn(() => "typed");
  const seen: { current?: ReturnType<typeof useVoiceInputController> } = {};
  function Editor() {
    const controls = useVoiceInputController({
      ownerKey: "editor",
      label: "Thread",
      readDraftMessage: read,
      subscribeToDraftChanges: () => () => {},
      selection: { start: 5, end: 5 },
      onChangeDraftMessage: commit,
      onChangeSelection: vi.fn(),
    });
    useEffect(() => {
      seen.current = controls;
    });
    return null;
  }
  try {
    await act(async () => root.render(<Editor />));
    await act(async () => {
      openLiveCall({
        environmentId: EnvironmentId.make("home"),
        threadId: ThreadId.make("one"),
        title: "One",
      });
      changeLiveCall({ confirmed: true });
    });
    expect(seen.current).toMatchObject({
      liveActive: true,
      freezesEditor: false,
      blocksSubmission: false,
    });
    expect(read).not.toHaveBeenCalled();
    expect(commit).not.toHaveBeenCalled();
  } finally {
    await act(async () => {
      root.unmount();
      endLiveCall();
    });
  }
});

it("only sends an explicitly confirmed dictation once after its draft is committed", async () => {
  const root = createRoot(document.createElement("div"));
  const seen: { current?: ReturnType<typeof useVoiceInputController> } = {};
  function Editor() {
    const controls = useVoiceInputController({
      ownerKey: "editor",
      label: "Thread",
      readDraftMessage: () => "",
      subscribeToDraftChanges: () => () => {},
      selection: { start: 0, end: 0 },
      onChangeDraftMessage: vi.fn(),
      onChangeSelection: vi.fn(),
    });
    useEffect(() => {
      seen.current = controls;
    });
    return null;
  }
  try {
    for (const send of [false, true]) {
      await act(async () => root.render(<Editor />));
      seen.current?.start();
      harness.phase = "recording";
      await act(async () => root.render(<Editor />));
      if (send) seen.current?.stopAndSend();
      else seen.current?.stop();
      harness.phase = "transcribing";
      await act(async () => root.render(<Editor />));
      expect(seen.current?.takeDictatedSend("")).toBe(false);
      const target = harness.start.mock.calls.at(-1)?.[0];
      target.commitDraft("dictated", { start: 8, end: 8 });
      harness.phase = "idle";
      await act(async () => root.render(<Editor />));
      expect(seen.current?.takeDictatedSend("dictated")).toBe(send);
      expect(seen.current?.takeDictatedSend("dictated")).toBe(false);
    }
  } finally {
    harness.phase = "idle";
    await act(async () => root.unmount());
  }
});
