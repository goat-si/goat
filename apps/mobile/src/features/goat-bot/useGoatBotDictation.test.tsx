// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { VoiceInputState } from "@goat2/client-runtime/voice-input";
import { act, StrictMode, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const voiceMock = vi.hoisted(() => ({
  state: { phase: "idle", error: null, errorAction: null } as VoiceInputState,
  available: true,
  input: null as null | {
    ownerKey: string | null;
    environmentId?: string | null;
    threadId?: string | null;
    label: string;
    readDraftMessage: () => string | null;
    subscribeToDraftChanges: (onChange: () => void) => () => void;
    onChangeDraftMessage: (text: string) => void;
    disabled?: boolean;
  },
  start: vi.fn(),
  stop: vi.fn(),
  cancel: vi.fn(),
}));

vi.mock("../voice-input/useVoiceInputController", () => ({
  useVoiceInputController: (input: NonNullable<typeof voiceMock.input>) => {
    voiceMock.input = input;
    const busy = voiceMock.state.phase !== "idle" && voiceMock.state.phase !== "error";
    return {
      isAvailable: voiceMock.available,
      state: voiceMock.state,
      audioLevels: { value: [] },
      elapsedSeconds: 2,
      isBusy: busy,
      freezesEditor: busy,
      blocksSubmission: busy,
      start: voiceMock.start,
      stop: voiceMock.stop,
      cancel: voiceMock.cancel,
    };
  },
}));

import { useGoatBotDictation, type GoatBotVoiceTarget } from "./useGoatBotDictation";

const targetA: GoatBotVoiceTarget = {
  ownerKey: "goat-bot:env-1:bot-a:",
  environmentId: EnvironmentId.make("env-1"),
  threadId: ThreadId.make("bot-a"),
};
const targetB: GoatBotVoiceTarget = {
  ownerKey: "goat-bot:env-1:bot-b:",
  environmentId: EnvironmentId.make("env-1"),
  threadId: ThreadId.make("bot-b"),
};

let cleanup: (() => Promise<void>) | null = null;
afterEach(async () => {
  await cleanup?.();
  cleanup = null;
  voiceMock.state = { phase: "idle", error: null, errorAction: null };
  voiceMock.available = true;
  voiceMock.input = null;
  voiceMock.start.mockReset();
  voiceMock.stop.mockReset();
  voiceMock.cancel.mockReset();
});

async function mountHarness(initialTarget: GoatBotVoiceTarget | null, initialText = "") {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  let latestText = initialText;
  let setExternalText: ((value: string) => void) | null = null;
  let currentTarget = initialTarget;

  function Harness(props: { readonly target: GoatBotVoiceTarget | null }) {
    const [text, setText] = useState(initialText);
    latestText = text;
    setExternalText = setText;
    useGoatBotDictation({
      target: props.target,
      label: props.target?.ownerKey ?? "Bot",
      text,
      editable: true,
      onChangeText: setText,
    });
    return <span data-text={text}>{text}</span>;
  }

  const renderTarget = async (nextTarget: GoatBotVoiceTarget | null) => {
    currentTarget = nextTarget;
    await act(async () => {
      root.render(<Harness target={currentTarget} />);
    });
  };
  await renderTarget(initialTarget);
  cleanup = () => act(async () => root.unmount());
  return {
    getText: () => latestText,
    setText: async (next: string) => {
      await act(async () => setExternalText?.(next));
    },
    renderTarget,
    unmount: async () => {
      await cleanup?.();
      cleanup = null;
    },
  };
}

it("cancels active dictation and drops late transcripts when switching to another bot owner (P2a)", async () => {
  voiceMock.state = { phase: "transcribing", error: null, errorAction: null };
  const harness = await mountHarness(targetA, "Draft A");
  const capturedFromA = voiceMock.input;
  expect(capturedFromA?.ownerKey).toBe(targetA.ownerKey);
  expect(capturedFromA?.readDraftMessage()).toBe("Draft A");

  // Switch to Bot B while Bot A was still transcribing.
  await harness.setText("Draft B");
  await harness.renderTarget(targetB);

  expect(voiceMock.cancel).toHaveBeenCalledTimes(1);
  // Bot A's captured callbacks can no longer read Bot B's draft or write into Bot B's box.
  expect(capturedFromA?.readDraftMessage()).toBeNull();
  await act(async () => {
    capturedFromA?.onChangeDraftMessage("Late transcript from Bot A");
  });
  expect(harness.getText()).toBe("Draft B");
});

it("cancels active dictation and ignores late transcripts after unmount (P2a)", async () => {
  voiceMock.state = { phase: "recording", error: null, errorAction: null };
  const harness = await mountHarness(targetA, "Draft A");
  const capturedFromA = voiceMock.input;

  await harness.unmount();

  expect(voiceMock.cancel).toHaveBeenCalledTimes(1);
  expect(capturedFromA?.readDraftMessage()).toBeNull();
  await act(async () => {
    capturedFromA?.onChangeDraftMessage("Late transcript after unmount");
  });
  expect(harness.getText()).toBe("Draft A");
});

it("does not cancel unrelated global dictation on owner switch when this owner is idle (P2a)", async () => {
  voiceMock.state = { phase: "idle", error: null, errorAction: null };
  const harness = await mountHarness(targetA, "Draft A");
  await harness.renderTarget(targetB);
  expect(voiceMock.cancel).not.toHaveBeenCalled();
});

it("stays mounted and accepts dictation after React StrictMode effect replay", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  let latestText = "Strict ";
  function StrictHarness() {
    const [text, setText] = useState("Strict ");
    latestText = text;
    useGoatBotDictation({
      target: targetA,
      label: "GOAT Bot",
      text,
      editable: true,
      onChangeText: setText,
    });
    return <span>{text}</span>;
  }
  await act(async () => {
    root.render(
      <StrictMode>
        <StrictHarness />
      </StrictMode>,
    );
  });
  cleanup = () => act(async () => root.unmount());
  expect(voiceMock.input?.readDraftMessage()).toBe("Strict ");
  await act(async () => {
    voiceMock.input?.onChangeDraftMessage("Strict mode works");
  });
  expect(latestText).toBe("Strict mode works");
});
