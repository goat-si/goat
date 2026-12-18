import { useFocusEffect } from "@react-navigation/native";
import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { voiceInputBlocksSubmission, type VoiceInputState } from "@goat2/client-runtime/voice-input";

import type { ComposerEditorSelection } from "../../components/ComposerEditor";
import { useLiveCall } from "../../state/liveCall";
import { useGlobalVoiceInput } from "./VoiceInputProvider";
import { createVoiceInputTarget, type VoiceInputTarget } from "./voiceInputSession";

const IDLE_STATE: VoiceInputState = { phase: "idle", error: null, errorAction: null };

export function useVoiceInputController(
  input: Pick<VoiceInputTarget, "environmentId" | "providerInstanceId" | "cwd" | "threadId"> & {
    readonly ownerKey: string | null;
    readonly label: string;
    readonly readDraftMessage: () => string | null;
    readonly subscribeToDraftChanges: (onChange: () => void) => () => void;
    readonly selection: ComposerEditorSelection;
    readonly disabled?: boolean;
    readonly hidden?: boolean;
    readonly onChangeDraftMessage: (value: string) => void;
    readonly onChangeSelection: (selection: ComposerEditorSelection) => void;
  },
) {
  const live = useLiveCall();
  const global = useGlobalVoiceInput();
  const { setOwnerFocused, session, requestAvailability } = global;
  const sendRequest = useRef<{ ownerKey: string; text: string | null } | null>(null);
  const latestInput = useRef(input);
  useLayoutEffect(() => {
    latestInput.current = input;
  });
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    requestAvailability?.();
    return () => {
      mounted.current = false;
    };
  }, [requestAvailability]);

  useFocusEffect(
    useCallback(() => {
      const ownerKey = input.ownerKey;
      if (!ownerKey || input.hidden) return;
      setOwnerFocused(ownerKey, true);
      return () => {
        sendRequest.current = null;
        setOwnerFocused(ownerKey, false);
      };
    }, [input.hidden, input.ownerKey, setOwnerFocused]),
  );

  const start = useCallback(() => {
    const captured = latestInput.current;
    if (!captured.ownerKey || captured.disabled) return;
    sendRequest.current = null;
    void session.start({
      ...createVoiceInputTarget(
        captured.ownerKey,
        captured.readDraftMessage,
        (text, selection) => {
          if (sendRequest.current?.ownerKey === captured.ownerKey) sendRequest.current.text = text;
          captured.onChangeDraftMessage(text);
          if (mounted.current && latestInput.current.ownerKey === captured.ownerKey) {
            latestInput.current.onChangeSelection(selection);
          }
        },
        captured.selection,
        captured.subscribeToDraftChanges,
        {
          environmentId: captured.environmentId,
          providerInstanceId: captured.providerInstanceId,
          cwd: captured.cwd,
          threadId: captured.threadId,
        },
      ),
      label: captured.label,
    });
  }, [session]);
  const state = global.ownerKey === input.ownerKey ? global.state : IDLE_STATE;
  const isBusy = voiceInputBlocksSubmission(state);
  return {
    micBusy: global.isBusy,
    liveActive: live !== null,
    isAvailable:
      global.isAvailableForEnvironment(input.environmentId ?? null) &&
      (!global.isBusy || global.ownerKey === input.ownerKey),
    state,
    audioLevels: global.audioLevels,
    elapsedSeconds: global.elapsedSeconds,
    isBusy,
    freezesEditor: isBusy,
    blocksSubmission: isBusy,
    start,
    stop: global.stop,
    // Only an explicit Stop and send can arm this. The normal confirmation edits the draft.
    stopAndSend: () => {
      if (state.phase !== "recording" || !input.ownerKey || input.hidden || input.disabled || live) return;
      sendRequest.current = { ownerKey: input.ownerKey, text: null };
      void global.stop();
    },
    takeDictatedSend: (text: string) => {
      if (isBusy || !sendRequest.current) return false;
      const request = sendRequest.current;
      sendRequest.current = null;
      return !live && state.phase === "idle" && request.ownerKey === input.ownerKey &&
        !input.hidden && !input.disabled && request.text === text;
    },
    cancel: global.cancel,
  };
}
