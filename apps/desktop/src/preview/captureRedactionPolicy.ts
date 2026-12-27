// Which documents a capture leaves unscreened, from the person's browserCaptureRedaction setting (AgentBrowserPolicy).
// Decided per frame from the origin the frame's own document names, so a site embedded in a local page stays screened.
// A secret GOAT filled wins over the setting: its tab, its thread and its origin are screened as if it were "all".
import { agentBrowserPolicy, isLoopbackOrigin, onCaptureRedactionChanged, type CaptureRedactionMode } from "./automation/browserPolicy.ts";
import { matchesFilledSecret } from "./captureRedactionDecide.ts";
import type { CollectedFrame, FrameDecision, LiveCandidates, LiveDecision } from "./captureRedactionTypes.ts";

export interface CaptureTaint {
  /** GOAT filled a secret in this tab or for its thread. */
  readonly tab: boolean;
  /** Origins GOAT filled a secret on, in any tab. */
  readonly origins: ReadonlySet<string>;
  /** Every value GOAT filled. */
  readonly values: ReadonlyArray<string>;
  /** GOAT filled more values than it keeps: values no longer holds all of them. */
  readonly forgot: boolean;
}

/** Read live: a fill or a changed setting counts from the next check, also in a capture that already runs. */
export interface CaptureExemption {
  /** Whether a frame is shown as it is. origin: window.origin of its document ("null" when it has none). */
  readonly frame: (origin: string | undefined) => boolean;
  /** Whether a filled value may be shown that nothing can recognize: then no capture is taken, in any mode. */
  readonly forgot: () => boolean;
  /** Every value GOAT filled, in any tab. */
  readonly filled: () => ReadonlyArray<string>;
  /** Whether any of these texts, alone or run together, holds one of them: such a frame is screened on any page. */
  readonly holdsFilled: (texts: ReadonlyArray<string>) => boolean;
  /** Whether nothing in the tab needs to be read at all. */
  readonly everything: () => boolean;
}

export const captureExemption = (
  taint: () => CaptureTaint,
  mode: () => CaptureRedactionMode = () => agentBrowserPolicy().captureRedaction,
): CaptureExemption => ({
  frame: (origin) => {
    const current = mode();
    if (current === "all" || origin === undefined) return false;
    const { tab, origins } = taint();
    if (tab || origins.has(origin)) return false;
    if (current === "skip-localhost") return isLoopbackOrigin(origin);
    // A document without an origin of its own cannot be told apart from one on a filled origin.
    return origins.size === 0 || /^https?:/u.test(origin);
  },
  forgot: () => taint().forgot,
  filled: () => taint().values,
  holdsFilled: (texts) => {
    const { values } = taint();
    return values.length > 0 && [...texts, texts.join(""), texts.join(" ")].some((text) => matchesFilledSecret(text, values));
  },
  everything: () => {
    if (mode() !== "off") return false;
    const { tab, origins } = taint();
    return !tab && origins.size === 0;
  },
});

/** Tells a running recording at once that a fill, or the setting, may bring screening back: it goes private until masked. */
export const onScreeningChanged =
  (onFill: (listener: () => void) => () => void) =>
  (listener: () => void): (() => void) => {
    const stops = [onFill(listener), onCaptureRedactionChanged(listener)];
    return () => { for (const stop of stops) stop(); };
  };

/** Every text and value of a frame, for holdsFilled. */
export const textsOf = ({ texts, fields }: Pick<CollectedFrame, "texts" | "fields">): ReadonlyArray<string> => [
  ...texts.map((item) => item.text),
  ...fields.map((field) => field.value),
];

/** Whether a filled value could stand in the text of a frame that was not read. unread: it has more than a capture reads. */
export const mayHideFilled = (exemption: CaptureExemption | undefined, unread: boolean): boolean =>
  unread && (exemption?.filled().length ?? 0) > 0;

/** Shows a whole frame. */
export const showFrame = ({ fields }: CollectedFrame): FrameDecision => ({
  show: fields.map((field) => field.index),
  mask: [],
  maskAllText: false,
  plain: fields.filter((field) => field.hiddenEmpty === true && field.value === "").map((field) => field.index),
});

/** showFrame for what a recorded frame changed. */
export const showLive = ({ fields, texts }: LiveCandidates): LiveDecision => ({
  show: fields.map((field) => field.index),
  unmask: texts.map((text) => text.index),
});
