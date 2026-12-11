import { createElement, useRef, type ReactNode } from "react";
import { Platform, View } from "react-native";
import { FullWindowOverlay } from "react-native-screens";

import { useGlobalVoiceInput } from "./VoiceInputProvider";
import { resolveVoiceComposerPresentation } from "./voiceInputPresentation";

type EdgeDictationPillModule = typeof import("./EdgeDictationPill");

// The pill (and the waveform and timer it draws) loads the first time dictation shows here.
let edgeDictationPillModule: EdgeDictationPillModule | undefined;
function loadEdgeDictationPill() {
  edgeDictationPillModule ??= require("./EdgeDictationPill") as EdgeDictationPillModule;
  return edgeDictationPillModule.EdgeDictationPill;
}

export function GlobalVoiceInputControl(props: { readonly children: ReactNode }) {
  const voice = useGlobalVoiceInput();
  const collapseRef = useRef<(() => void) | null>(null);
  const presentation = resolveVoiceComposerPresentation(voice.state, voice.elapsedSeconds);
  const visible =
    presentation.statusLabel !== null &&
    !(voice.ownerKey && voice.focusedOwners.has(voice.ownerKey));
  const pill = visible ? createElement(loadEdgeDictationPill(), { collapseRef }) : null;
  return (
    <>
      <View
        className="flex-1"
        onStartShouldSetResponderCapture={() => {
          collapseRef.current?.();
          return false;
        }}
      >
        {props.children}
      </View>
      {pill && Platform.OS === "ios" ? <FullWindowOverlay>{pill}</FullWindowOverlay> : pill}
    </>
  );
}
