import { useRef, type ReactNode } from "react";
import { Platform, View } from "react-native";
import { FullWindowOverlay } from "react-native-screens";

import {
  useEndedLiveCall,
  useLiveCall,
  type EndedLiveCall,
  type LiveCall,
} from "../../state/liveCall";
import { deriveLiveSheetPresentation } from "../../lib/adaptive-viewport";
import { deferredScreen } from "../layout/deferredRouteScreen";
import { useAdaptiveViewport, useWindowDetailFrame } from "../../native/adaptive-layout-context";
import { useGlobalVoiceInput } from "./VoiceInputProvider";
import { resolveVoiceComposerPresentation } from "./voiceInputPresentation";

type EdgeDictationPillModule = typeof import("./EdgeDictationPill");

// The pill (and the waveform and timer it draws) loads the first time dictation shows here.
let edgeDictationPillModule: EdgeDictationPillModule | undefined;
function loadEdgeDictationPill() {
  edgeDictationPillModule ??= require("./EdgeDictationPill") as EdgeDictationPillModule;
  return edgeDictationPillModule.EdgeDictationPill;
}
const DeferredEdgeDictationPill = deferredScreen(loadEdgeDictationPill);

const DeferredLiveOrb = deferredScreen<{
  readonly call: LiveCall | null;
  readonly ended: EndedLiveCall | null;
}>(() => (require("./LiveOrb") as typeof import("./LiveOrb")).LiveOrb,
);

function LiveOverlay() {
  const call = useLiveCall();
  // A finished call can leave its transcript on screen; it holds no microphone.
  const ended = useEndedLiveCall();
  const viewport = useAdaptiveViewport();
  const detail = useWindowDetailFrame();
  if (!call && !ended) return null;
  // The tablet panel is non-modal: VoiceOver keeps reaching the list and the thread beside it.
  const docked = viewport !== null && deriveLiveSheetPresentation({ viewport, detail }).kind === "panel";
  const orb = <DeferredLiveOrb call={call} ended={ended} />;
  return Platform.OS === "ios" ? (
    <FullWindowOverlay unstable_accessibilityContainerViewIsModal={(call?.expanded ?? true) && !docked}>{orb}</FullWindowOverlay>
  ) : (
    orb
  );
}

export function GlobalVoiceInputControl(props: { readonly children: ReactNode }) {
  const voice = useGlobalVoiceInput();
  const collapseRef = useRef<(() => void) | null>(null);
  const presentation = resolveVoiceComposerPresentation(voice.state, voice.elapsedSeconds);
  const visible =
    presentation.statusLabel !== null &&
    !(voice.ownerKey && voice.focusedOwners.has(voice.ownerKey));
  const pill = visible ? <DeferredEdgeDictationPill collapseRef={collapseRef} /> : null;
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
      <LiveOverlay />
    </>
  );
}
