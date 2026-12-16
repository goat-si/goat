// Playout state of the assistant's voice: one controller for every output path (the WebRTC audio element and
// the PCM player). "ducked" is a reversible dip while the person may be starting to speak; "cut" is a confirmed
// interrupt and ends only when the next valid reply starts. Speaker mute is the person's own choice and
// outlives both, a reconnect and a replaced output.

export type LivePlayoutState = "normal" | "ducked" | "cut";
/** Applies a gain (0..1) to one real output. rampSeconds is a hint for outputs that can ramp. */
export type LivePlayoutSink = (gain: number, rampSeconds: number) => void;

export const LIVE_DUCK_GAIN = 0.18;
const DUCK_RAMP_SECONDS = 0.08;
const RESTORE_RAMP_SECONDS = 0.12;
const CUT_RAMP_SECONDS = 0.02;

export interface LivePlayout {
  readonly state: LivePlayoutState;
  readonly speakerMuted: boolean;
  /** The output generation the current cut belongs to, when the transport names one. */
  readonly cutGeneration: string | null;
  targetGain(): number;
  /** The person may be speaking over the reply: dip, only from normal. */
  duck(): void;
  /** The dip was noise: back to normal. Never releases a cut. */
  releaseDuck(): void;
  /** Confirmed interrupt. */
  cut(generation?: string): void;
  /** The next valid reply starts. Refused for the generation that was cut. Returns whether output resumed. */
  resume(generation?: string): boolean;
  setSpeakerMuted(muted: boolean): void;
  /** Registers an output; it receives the current gain at once. */
  addSink(sink: LivePlayoutSink): () => void;
  /** A new call: normal state, no sinks. Speaker mute is kept unless asked otherwise. */
  reset(options?: { readonly clearSpeakerMute?: boolean }): void;
}

export function createLivePlayout(): LivePlayout {
  let state: LivePlayoutState = "normal";
  let speakerMuted = false;
  let cutGeneration: string | null = null;
  const sinks = new Set<LivePlayoutSink>();

  const targetGain = () => (speakerMuted || state === "cut" ? 0 : state === "ducked" ? LIVE_DUCK_GAIN : 1);
  const apply = (rampSeconds: number) => {
    const gain = targetGain();
    for (const sink of sinks) {
      try {
        sink(gain, rampSeconds);
      } catch {
        // One broken output must not stop the others.
      }
    }
  };

  return {
    get state() {
      return state;
    },
    get speakerMuted() {
      return speakerMuted;
    },
    get cutGeneration() {
      return cutGeneration;
    },
    targetGain,
    duck() {
      if (state !== "normal") return;
      state = "ducked";
      apply(DUCK_RAMP_SECONDS);
    },
    releaseDuck() {
      if (state !== "ducked") return;
      state = "normal";
      apply(RESTORE_RAMP_SECONDS);
    },
    cut(generation) {
      state = "cut";
      cutGeneration = generation ?? null;
      apply(CUT_RAMP_SECONDS);
    },
    resume(generation) {
      if (state === "cut" && generation !== undefined && generation === cutGeneration) return false;
      const changed = state !== "normal";
      state = "normal";
      cutGeneration = null;
      if (changed) apply(RESTORE_RAMP_SECONDS);
      return true;
    },
    setSpeakerMuted(muted) {
      if (speakerMuted === muted) return;
      speakerMuted = muted;
      apply(CUT_RAMP_SECONDS);
    },
    addSink(sink) {
      sinks.add(sink);
      try {
        sink(targetGain(), 0);
      } catch {
        // The output is not ready yet; the next change reaches it.
      }
      return () => {
        sinks.delete(sink);
      };
    },
    reset(options) {
      state = "normal";
      cutGeneration = null;
      sinks.clear();
      if (options?.clearSpeakerMute) speakerMuted = false;
    },
  };
}

/** The one controller of the running call. */
export const livePlayout: LivePlayout = createLivePlayout();
