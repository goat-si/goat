// Seam (lane F): replaces v1 apps/web/src/components/chat/ComposerVoiceButton.tsx @916b5cc. Voice input (dictation, speech models, environment speech) is not in GOAT 2. The lifted ComposerPrimaryActions only
// draws the button when given voiceControl, which GOAT 2 never passes; the props type is v1's.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export interface ComposerVoiceButtonProps {
  readonly disabled?: boolean;
  readonly onClick: () => void;
  readonly environmentSpeech?: {
    readonly label: string;
    readonly selected: boolean;
    readonly destinations: ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly label: string }>;
    readonly enable: (id: EnvironmentId) => void;
    readonly disable: () => void;
    readonly environmentId: EnvironmentId;
    readonly canManage: boolean;
    readonly streamingAvailable: boolean;
    readonly transcribeAfterStop: boolean;
    readonly setTranscribeAfterStop: (value: boolean) => void;
    readonly resolveContext: (id: EnvironmentId) => Promise<unknown>;
  };
}

export function ComposerVoiceButton(_props: ComposerVoiceButtonProps) {
  return null;
}
