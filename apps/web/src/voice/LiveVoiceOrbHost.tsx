// Lazy entry of the Live UI: the side panel while expanded, the floating pill while docked.
// Loaded by LiveVoiceWorkspaceHost only while a call runs, failed, or ended with its transcript on screen.
import "../i18n/groups/liveVoiceOrb.ts";
import { sampleLiveVoiceAudioLevels } from "./liveVoiceAudioMeter.ts";
import { isLiveVoiceSessionActive, useLiveVoiceSnapshot } from "./liveVoiceSession.ts";
import { deriveLiveVoiceOrbState } from "./liveVoiceStateMachine.ts";
import { useLiveTimelineSummary } from "./liveVoiceTimeline.ts";
import { LiveVoicePanel } from "./LiveVoicePanel.tsx";
import { LiveVoicePill } from "./LiveVoicePill.tsx";

export interface LiveVoiceOrbHostProps {
  readonly onOpenVoiceSettings?: (() => void) | undefined;
  /** Opens a thread in the workspace. The call continues. */
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

export function LiveVoiceOrbHost({ onOpenVoiceSettings, onOpenThread }: LiveVoiceOrbHostProps) {
  const snap = useLiveVoiceSnapshot();
  const summary = useLiveTimelineSummary();
  const levels = sampleLiveVoiceAudioLevels(snap.muted);
  const visualState = deriveLiveVoiceOrbState({
    sessionState: snap.state,
    muted: snap.muted,
    vadActive: snap.vadActive,
    inputLevel: levels.inputLevel,
    outputLevel: levels.outputLevel,
    runningActivityCount: summary.runningCount,
    interruptedAtMs: snap.interruptedAtMs,
    reconnecting: snap.reconnecting,
    switching: snap.switching,
    ended: snap.state === "closed" && snap.endedAtMs !== null,
    setupNeeded: snap.errorCause === "setup_needed",
    phase: snap.phase,
  });
  if (!visualState) return null;
  if (snap.presentation === "docked" && isLiveVoiceSessionActive(snap)) {
    return <LiveVoicePill snap={snap} visualState={visualState} summary={summary} />;
  }
  return (
    <LiveVoicePanel
      snap={snap}
      visualState={visualState}
      summary={summary}
      onOpenVoiceSettings={onOpenVoiceSettings}
      onOpenThread={onOpenThread}
    />
  );
}

export default LiveVoiceOrbHost;
