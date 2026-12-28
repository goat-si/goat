// Shared wire & decision types for CaptureRedaction.ts, RecordingRedaction.ts, and captureRedactionPage.ts.

export interface RedactionRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** The visual viewport of a pinch zoomed page: its place in the layout viewport and its scale. */
export interface PinchZoom {
  readonly x: number;
  readonly y: number;
  readonly scale: number;
}

export interface CollectedField {
  readonly index: number;
  readonly type: string | null;
  readonly autocomplete: string | null;
  readonly name: string | null;
  readonly id: string | null;
  readonly ariaLabel?: string | null;
  readonly placeholder?: string | null;
  readonly title?: string | null;
  readonly label?: string | null;
  readonly value: string;
  readonly maskedByCss?: boolean;
  /** True only when an input/textarea is strictly empty ("") and genuinely hidden/offscreen/0x0. */
  readonly hiddenEmpty?: boolean;
}

export interface CollectedText {
  readonly index: number;
  readonly text: string;
  readonly groupId?: number;
  readonly leadingSep?: string;
  readonly maskedByCss?: boolean;
}

export interface CollectedFrame {
  readonly fields: ReadonlyArray<CollectedField>;
  readonly texts: ReadonlyArray<CollectedText>;
  /** UTF-8 bytes of text collected. */
  readonly used: number;
  /** The text budget ran out: every text-bearing element must be masked. */
  readonly overflow: boolean;
  /** window.origin of the document this was read from. */
  readonly origin?: string;
  /** A srcdoc frame can share an opaque origin with the top document. */
  readonly sharesOpaqueOrigin?: boolean;
}

export interface FrameDecision {
  readonly show: ReadonlyArray<number>;
  readonly mask: ReadonlyArray<number>;
  readonly maskAllText: boolean;
  /** Of show: hidden empty fields that would be shown in sight too, so that they may come into view. */
  readonly plain?: ReadonlyArray<number>;
  /** Shown fields that would be masked if they held anything: an instruction not to write a secret there is no proof. */
  readonly whileEmpty?: ReadonlyArray<number>;
}

export interface FrameVerification {
  readonly ok: boolean;
  /** Legacy compatibility counter (always 0 under zero-DOM-mutation redaction). */
  readonly forced: number;
  /** Rect-resolution or live-overlay verification failures: > 0 refuses capture/recording. */
  readonly failures: number;
  /** Viewport- and overflow-clipped CSS rectangles to paint opaque #808080 on host PNG. */
  readonly rects?: ReadonlyArray<RedactionRect>;
  /** Viewport-clipped content-box offsets of shown child iframe owners keyed by frameId. */
  readonly childFrameRects?: Readonly<Record<string, RedactionRect>>;
  /** Screenshots: this frame's CSS pixels per CSS pixel inside each of those iframes. Null: not a plain scale. */
  readonly childFrameScale?: Readonly<Record<string, { readonly x: number; readonly y: number } | null>>;
  /** Iframe, object and embed elements that stay masked, rendered or not. */
  readonly hiddenOwners?: number;
  /** Screenshots: per rect, the box around every position it had since the masks were first verified. */
  readonly sweptRects?: ReadonlyArray<RedactionRect>;
  /** Screenshots: how far an edge of each child iframe's box was since then, at most, from where it is now (CSS pixels). */
  readonly childFrameDrift?: Readonly<Record<string, number>>;
  /** Screenshots: something moved, or may have, further than sweptRects covers. Fine only where nothing is masked. */
  readonly drifted?: boolean;
  /** Screenshots: the frame masks something, rendered or not. Absent counts as true. */
  readonly masked?: boolean;
  /** Screenshots: the frame masks text or a field whose value it could show elsewhere. Absent counts as true. */
  readonly hides?: boolean;
  /** Screenshots: a field that is not drawn holds a secret, or could take one for a moment. Absent counts as true. */
  readonly couldTakeSecret?: boolean;
  /** Screenshots: every text run and shown field the page changed since the masks were first verified, to be judged. */
  readonly changed?: { readonly texts: ReadonlyArray<CollectedText>; readonly fields: ReadonlyArray<CollectedField> };
  /** Screenshots: how many elements that may have shown a shadow root were taken out of the page (helper takeOut). */
  readonly takenOut?: number;
  /**
   * Screenshots: changed holds the text of changes from before main's decision that hid nothing in this frame. How many
   * elements they took out (helper takeOut(true)). Main masks those changes (helper maskEarly) if another frame hides or could take a secret.
   */
  readonly early?: number;
  /** Frame devicePixelRatio at verification time. */
  readonly dpr?: number;
  /** Frame CSS viewport width at verification time. */
  readonly viewportWidth?: number;
  /** Frame CSS viewport height at verification time. */
  readonly viewportHeight?: number;
  /** Screenshots: set while the page is pinch zoomed. */
  readonly pinch?: PinchZoom;
}

export type LiveFieldCandidate = CollectedField;

export interface LiveTextGroupSegment {
  readonly text: string;
  readonly leadingSep?: string;
  readonly own?: boolean;
}

export interface LiveTextCandidate {
  readonly index: number;
  /** Every text node the masked element would show again, each checked on its own. */
  readonly texts: ReadonlyArray<string>;
  /** Full inline block text run when this element shares a block with sibling text nodes. */
  readonly groupTexts?: ReadonlyArray<LiveTextGroupSegment>;
  readonly maskedByCss?: boolean;
}

export interface LiveCandidates {
  readonly fields: ReadonlyArray<LiveFieldCandidate>;
  readonly texts: ReadonlyArray<LiveTextCandidate>;
}

/** Main's clear-only answer: the candidate fields to show and the candidate elements to unmask. */
export interface LiveDecision {
  readonly show: ReadonlyArray<number>;
  readonly unmask: ReadonlyArray<number>;
}

/** adopt(): the root was already known, newly adopted with a mask from its creation, or found bare (never masked). */
export type AdoptResult = "kept" | "added" | "bare" | "failed";

/** Where everything that stays masked is in a frame, in its viewport's CSS pixels. */
export interface MaskGeometry {
  readonly rects: RedactionRect[];
  readonly childFrameRects: Record<string, RedactionRect>;
  readonly childFrameScale: Record<string, { readonly x: number; readonly y: number } | null>;
  readonly failures: number;
  readonly hiddenOwners: number;
  readonly viewportWidth: number;
  readonly viewportHeight: number;
  readonly dpr: number;
  /** Full-page screenshots: how far the viewport was from the start of the picture. Else 0. */
  readonly scrollX: number;
  readonly scrollY: number;
  readonly pinch?: PinchZoom;
}
