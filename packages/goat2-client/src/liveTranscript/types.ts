import type {
  LiveV2Caption,
  LiveV2ServerFrame,
  LiveV2Work,
  LiveV2Role,
  LiveV2Phase,
  LiveV2Status,
  LiveV2Notice,
  LiveV2Activity,
} from "@goat2/contracts-rs";

export type LiveRole = LiveV2Role;
export type LiveUtteranceState = "interim" | "streaming" | "final" | "interrupted" | "incomplete";
export interface LiveUtterance {
  readonly kind: "utterance";
  readonly id: string;
  readonly role: LiveRole;
  readonly text: string;
  readonly source: string;
  readonly held: string;
  readonly folded: boolean;
  readonly state: LiveUtteranceState;
  readonly providerFinal: boolean;
  /**
   * Every part of this user line came from a recognizer (sourceKind "audio"). Only such lines get speech clean-up; a
   * typed line or one of unknown provenance (a v2 host caption, which may echo typed text) is shown as it is. Kept on
   * the row, so it survives the call ending and the transcript being archived.
   */
  readonly heard?: boolean;
  readonly lang: "ko" | "en" | "und";
  readonly startedAtMs: number;
  readonly paragraphBreaks: readonly number[];
}
export type LiveActivityKind = LiveV2Activity;
export type LiveActivityState =
  | "accepted"
  | "running"
  | "needs_approval"
  | "needs_input"
  | "done"
  | "failed"
  | "declined"
  | "cancelled"
  | "unknown";
export interface LiveActivity {
  readonly kind: "activity";
  readonly id: string;
  readonly revision: number;
  readonly activity: LiveActivityKind;
  readonly state: LiveActivityState;
  readonly title: {
    readonly key: string;
    readonly params?: Readonly<Record<string, string | number>>;
  };
  readonly meta?: { readonly machineName?: string; readonly model?: string };
  readonly target?: { readonly threadId: string; readonly title: string };
  readonly targetRef?: string;
  readonly rows?: readonly {
    readonly threadId?: string;
    readonly label: string;
    readonly status?: string;
  }[];
  readonly detail?: string;
  readonly preview?: { readonly targetRef: string; readonly alt: string };
  /** What an approval runs, complete. action and digest: a host job, whose approval must name this digest. */
  readonly approval?: { readonly text: string; readonly risk: "external" | "destructive"; readonly action?: string; readonly digest?: string };
  readonly groupId?: string;
  readonly links?: Readonly<LiveV2Work["links"]>;
  readonly actions?: Readonly<LiveV2Work["actions"]>;
  readonly requestId?: string;
  readonly noticeId?: string;
  readonly resultCode?: string;
  readonly startedAtMs: number;
  readonly endedAtMs?: number;
}
export interface LiveMarker {
  readonly kind: "marker";
  readonly id: string;
  readonly marker: "call_started" | "call_ended" | "reconnected" | "target_changed";
  readonly atMs: number;
  readonly label?: string;
}
export type LiveTimelineItem = LiveUtterance | LiveActivity | LiveMarker;
export type LiveDeltaMode = "append" | "replace";
export interface LiveTranscriptInput {
  readonly role: LiveRole;
  readonly itemId?: string | undefined;
  readonly utteranceId?: string | undefined;
  readonly turnId?: string | undefined;
  readonly outputGeneration?: string | undefined;
  readonly text: string;
  readonly mode: LiveDeltaMode | "final" | "legacy_unknown";
  readonly atMs: number;
  readonly sourceKind?: "audio" | "text";
  readonly flatCodex?: boolean;
  readonly previewRevision?: number;
}

export type LiveTimelineEvent =
  | ({ kind: "transcript" } & LiveTranscriptInput)
  | {
      kind: "speech_start";
      role: LiveRole;
      atMs: number;
      itemId?: string | undefined;
      turnId?: string | undefined;
    }
  | { kind: "barge_in"; atMs: number; heardChars?: number; cancelledTurn?: string }
  | { kind: "turn_started"; turnId: string; atMs: number }
  | { kind: "activity"; activity: LiveActivity }
  | { kind: "marker"; marker: LiveMarker }
  | { kind: "tick"; nowMs: number }
  | { kind: "call_end"; atMs: number }
  | { kind: "frame"; frame: LiveV2ServerFrame; atMs: number };

export interface LiveSegment {
  readonly id: string;
  readonly row: string;
  readonly role: LiveRole;
  readonly itemId: string | undefined;
  readonly utteranceId: string | undefined;
  readonly generation: string | undefined;
  readonly turn: string | undefined;
  readonly rev: number;
  readonly raw: string;
  readonly visible: string;
  readonly started: number;
  readonly at: number;
  readonly flush: number | undefined;
  readonly status: "open" | "final" | "timeout" | "interrupted" | "discarded" | "incomplete";
  readonly owner: LiveTranscriptInput["sourceKind"];
  readonly boundary: boolean;
  readonly scope: number;
  readonly reserved: boolean;
  readonly previewRevision: number | undefined;
}

export interface LiveTimeline {
  readonly items: readonly LiveTimelineItem[];
  readonly segments: readonly LiveSegment[];
  readonly serial: number;
  readonly nextFlushAtMs: number | undefined;
  readonly sessionId?: string;
  readonly epoch?: string;
  readonly seq: number;
  readonly scopeRevision: number;
  readonly needsResync: boolean;
  readonly closed: boolean;
  readonly phase?: LiveV2Phase;
  readonly error?: LiveV2Status;
  readonly notices: readonly LiveV2Notice[];
  readonly cuts: readonly string[];
  readonly cancelledTurns: readonly string[];
  readonly awaitingBoundary: boolean;
  readonly jobs: ReadonlyMap<string, number>;
}
export type CaptionInput = LiveV2Caption;
