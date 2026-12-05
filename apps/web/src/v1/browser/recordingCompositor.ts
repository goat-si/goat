// GOAT 2 adaptation of v1 apps/web/src/browser/recordingCompositor.ts @916b5ccc1b2 (scripts/v1-lift.d/browser.txt
// "adapted:"). v1's frame loop, first-frame size, letterboxing and idle repaint are unchanged. Changed (plan 261129
// slice 2b Revision A1/A2; PRD part3/cursor.md rows 4 and 10, browser.md row 16: one canvas compositor, no in-page
// recording cursor, no key-press labels in 2b):
// - the click ring (:157-185) is gone: the agent cursor is painted with @goat2/agent-cursor/canvas paintAgentCursor,
//   and a plain human arrow follows the person's pointer ("pointer-move" in video pixels, v1 "pointer" presses in
//   guest CSS pixels); a press shows the cursor spec's ripple under the human arrow when showMousePresses is on;
// - v1 "key" inputs draw nothing (key labels come with 2c, gated in main);
// - "private" (window.goat2Desktop.preview.recording.onPrivate, folded into onInput by the previewBridge seam): while
//   the tab is private every frame is a solid neutral frame reading "Private"; no page pixel or cursor is drawn.
import type { DesktopPreviewRecordingInput } from "@goat/contracts";
import { cursorSpec } from "@goat2/agent-cursor";
import { type CanvasCursorFrame, paintAgentCursor, rippleProgress } from "@goat2/agent-cursor/canvas";

/** The agent cursor as the compositor draws it: video pixels, CSS-to-video scale; `acting` starts the ripple. */
export type RecordingAgentCursor = Omit<CanvasCursorFrame, "rippleAgeMs"> & { readonly acting?: boolean };

/** v1 DesktopPreviewRecordingInput plus the GOAT 2 inputs (shared contract with apps/desktop, lane P3-B). */
export type RecordingCompositorInput =
  | DesktopPreviewRecordingInput
  /** The person's pointer in video pixels (guest CSS px * zoom * devicePixelRatio), at most one per animation frame. */
  | { readonly type: "pointer-move"; readonly x: number; readonly y: number }
  /** The tab is private: only the private frame is drawn until it is false again. */
  | { readonly type: "private"; readonly private: boolean }
  /** The agent cursor, or null when it is hidden. */
  | { readonly type: "agent-cursor"; readonly cursor: RecordingAgentCursor | null };

interface RecordingDecorationOptions {
  readonly showKeyPresses: boolean;
  readonly showMousePresses: boolean;
  readonly frameRate: number;
}

export async function createRecordingCompositor(
  source: MediaStream,
  options: RecordingDecorationOptions,
  subscribe: (listener: (input: RecordingCompositorInput) => void) => () => void,
) {
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d", { alpha: false });
  if (!context) throw new Error("Recording canvas is unavailable.");
  const video = document.createElement("video");
  video.muted = true;
  video.playsInline = true;
  video.srcObject = source;
  const settings = source.getVideoTracks()[0]?.getSettings();
  canvas.width = settings?.width ?? 1920;
  canvas.height = settings?.height ?? 1080;
  const decorations = new RecordingDecorations(options);
  let disposed = false;
  let sized = false;
  let frameId: number | undefined;
  let timer: number | undefined;
  let lastActivity = performance.now();
  const draw = () => {
    if (disposed || video.readyState < 2) return;
    // The encoded size stays at the first frame's: avc1 MP4 stores one set of decoder
    // parameters, so a resized source is letterboxed instead of changing the stream size.
    if (!sized) {
      canvas.width = video.videoWidth || canvas.width;
      canvas.height = video.videoHeight || canvas.height;
      sized = true;
    }
    const sourceWidth = video.videoWidth || canvas.width;
    const sourceHeight = video.videoHeight || canvas.height;
    const fit = Math.min(canvas.width / sourceWidth, canvas.height / sourceHeight);
    const width = Math.round(sourceWidth * fit);
    const height = Math.round(sourceHeight * fit);
    const left = Math.floor((canvas.width - width) / 2);
    const top = Math.floor((canvas.height - height) / 2);
    const now = performance.now();
    if (decorations.isPrivate) {
      drawPrivateFrame(context, canvas.width, canvas.height);
    } else {
      if (width < canvas.width || height < canvas.height) {
        context.fillStyle = "#000";
        context.fillRect(0, 0, canvas.width, canvas.height);
      }
      context.drawImage(video, left, top, width, height);
      context.save();
      context.translate(left, top);
      decorations.draw(context, width / sourceWidth, sourceWidth, now);
      context.restore();
    }
    window.clearTimeout(timer);
    // captureStream only emits on a draw; repainting an idle frame lets the encoder sharpen it.
    const idle = decorations.isPrivate || now - lastActivity >= 2000 ? 500 : 1000 / options.frameRate;
    timer = window.setTimeout(draw, decorations.isPrivate ? idle : Math.min(decorations.nextRedraw(now) ?? idle, idle));
  };
  const frame = () => {
    if (disposed) return;
    lastActivity = performance.now();
    draw();
    frameId = video.requestVideoFrameCallback(frame);
  };
  const output = canvas.captureStream(options.frameRate);
  let unsubscribe: (() => void) | undefined;
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    unsubscribe?.();
    window.clearTimeout(timer);
    if (frameId !== undefined) video.cancelVideoFrameCallback(frameId);
    video.pause();
    video.srcObject = null;
    for (const track of output.getTracks()) track.stop();
    canvas.width = 0;
    canvas.height = 0;
  };
  try {
    unsubscribe = subscribe((input) => {
      lastActivity = performance.now();
      decorations.apply(input, performance.now());
      draw();
    });
    frameId = video.requestVideoFrameCallback(frame);
    await video.play();
    draw();
    return { stream: output, dispose };
  } catch (error) {
    dispose();
    throw error;
  }
}

const PRIVATE_FRAME_BACKGROUND = "#3f3f46";
const PRIVATE_FRAME_FOREGROUND = "#fafafa";

/** A solid neutral frame reading "Private": nothing of the page while the tab is private. */
function drawPrivateFrame(context: CanvasRenderingContext2D, width: number, height: number) {
  context.save();
  context.fillStyle = PRIVATE_FRAME_BACKGROUND;
  context.fillRect(0, 0, width, height);
  context.fillStyle = PRIVATE_FRAME_FOREGROUND;
  context.font = `500 ${Math.max(16, Math.round(Math.min(width, height) / 18))}px system-ui, sans-serif`;
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText("Private", width / 2, height / 2);
  context.restore();
}

// A plain arrow for the person's pointer, in CSS pixels with the hotspot at the tip: white with a dark outline.
const HUMAN_ARROW: readonly (readonly [number, number])[] = [
  [0, 0],
  [0, 16],
  [4, 12.5],
  [6.8, 18.6],
  [9.2, 17.6],
  [6.5, 11.6],
  [11.6, 11.6],
];
const ripple = cursorSpec.phases.acting.ripple;

class RecordingDecorations {
  /** Where the person's pointer is: video pixels (pointer-move) or guest CSS pixels (v1 presses). */
  private human: {
    space: "video" | "css";
    x: number;
    y: number;
    pressedAt: number | null;
  } | null = null;
  /** The guest page's CSS width from the last press; the video's width over it is zoom times display scale. */
  private pageWidth: number | null = null;
  private agent: { cursor: RecordingAgentCursor; actingAt: number | null } | null = null;
  isPrivate = false;

  constructor(private readonly options: RecordingDecorationOptions) {}

  apply(input: RecordingCompositorInput, now: number) {
    if (input.type === "private") {
      this.isPrivate = input.private;
    } else if (input.type === "clear") {
      this.human = null;
      this.agent = null;
    } else if (input.type === "pointer-move") {
      this.human = { space: "video", x: input.x, y: input.y, pressedAt: this.human?.pressedAt ?? null };
    } else if (input.type === "pointer") {
      this.pageWidth = input.width;
      const pressed = input.phase === "down" || input.phase === "click";
      this.human = {
        space: "css",
        x: input.x,
        y: input.y,
        pressedAt: pressed && this.options.showMousePresses ? now : (this.human?.pressedAt ?? null),
      };
    } else if (input.type === "agent-cursor") {
      const cursor = input.cursor;
      if (cursor === null) {
        this.agent = null;
      } else {
        const startsActing = cursor.acting === true && this.agent?.cursor.acting !== true;
        this.agent = { cursor, actingAt: startsActing ? now : (this.agent?.actingAt ?? null) };
      }
    }
  }

  nextRedraw(now: number): number | null {
    const human = this.human?.pressedAt;
    const agent = this.agent?.actingAt;
    const rippling =
      (human !== null && human !== undefined && rippleProgress(now - human) !== null) ||
      (agent !== null && agent !== undefined && rippleProgress(now - agent) !== null);
    return rippling ? 1000 / this.options.frameRate : null;
  }

  /** `fit`: canvas pixels per video pixel (letterbox scale); the context origin is the video's top left. */
  draw(context: CanvasRenderingContext2D, fit: number, sourceWidth: number, now: number) {
    const human = this.human;
    if (human) {
      const cssScale = this.pageWidth ? sourceWidth / this.pageWidth : globalThis.devicePixelRatio || 1;
      const toVideo = human.space === "css" ? cssScale : 1;
      const x = human.x * toVideo * fit;
      const y = human.y * toVideo * fit;
      const scale = cssScale * fit;
      const progress = rippleProgress(human.pressedAt === null ? null : now - human.pressedAt);
      if (progress !== null) {
        const radius =
          (ripple.diameterPx / 2) * (ripple.fromScale + (ripple.toScale - ripple.fromScale) * progress) * scale;
        context.save();
        context.globalAlpha = 1 - progress;
        context.fillStyle = ripple.color;
        context.beginPath();
        context.arc(x, y, radius, 0, Math.PI * 2);
        context.fill();
        context.restore();
      }
      context.save();
      context.translate(x, y);
      context.scale(scale, scale);
      context.beginPath();
      HUMAN_ARROW.forEach(([vx, vy], i) => (i === 0 ? context.moveTo(vx, vy) : context.lineTo(vx, vy)));
      context.closePath();
      context.fillStyle = "#ffffff";
      context.fill();
      context.lineJoin = "round";
      context.lineWidth = 1;
      context.strokeStyle = "#111111";
      context.stroke();
      context.restore();
    }
    const agent = this.agent;
    if (agent) {
      const { acting: _acting, ...cursor } = agent.cursor;
      paintAgentCursor(context, {
        ...cursor,
        x: cursor.x * fit,
        y: cursor.y * fit,
        scale: cursor.scale * fit,
        rippleAgeMs: agent.actingAt === null ? null : now - agent.actingAt,
      });
    }
  }
}
