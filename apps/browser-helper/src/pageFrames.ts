// BD-201: Non-sensitive child frame walking (same-origin, about:blank/srcdoc, safe cross-origin)
// and per-frame backendNodeId epoch routing for @goat2/browser-helper pageAdapter.ts.
import type { Frame, Page } from "playwright-core";
import { DOM_OBSERVE_SCRIPT, type DomObserveQuery } from "./domScripts.ts";
import {
  isSensitiveOopifOrigin,
  type ObservationDraftElement,
  type ObservedFrame,
} from "./observation.ts";

export interface RawObserveResult {
  readonly url: string;
  readonly title: string;
  readonly contentType?: "application/pdf";
  readonly frames: ReadonlyArray<ObservedFrame>;
  readonly elements: ReadonlyArray<ObservationDraftElement>;
  readonly omittedCap: number;
}

const MAX_OBSERVED_CHILD_FRAMES = 8;
const MAX_OBSERVED_FRAME_DEPTH = 2;
const CROSS_ORIGIN_MIN_EDGE = 32;

function originOfFrameUrl(url: string): string | null {
  try {
    const parsed = new URL(url);
    return parsed.origin === "null" ? null : parsed.origin;
  } catch {
    return null;
  }
}

function isInheritedFrameUrl(url: string): boolean {
  const trimmed = url.trim().toLowerCase();
  return (
    trimmed === "" ||
    trimmed === "about:blank" ||
    trimmed.startsWith("about:blank?") ||
    trimmed.startsWith("about:blank#") ||
    trimmed === "about:srcdoc" ||
    trimmed.startsWith("about:srcdoc?") ||
    trimmed.startsWith("about:srcdoc#")
  );
}

export function createChildFrameTracker(worldIdStride: number, nextEpoch: () => number) {
  const childFrameEpochs = new Map<number, { readonly frame: Frame; readonly frameId: string }>();
  const frameToEpoch = new WeakMap<Frame, { readonly epoch: number; readonly frameId: string }>();

  const clear = () => {
    childFrameEpochs.clear();
  };

  const ensureRegistry = async (frame: Frame, frameId: string): Promise<number> => {
    let entry = frameToEpoch.get(frame);
    if (!entry) {
      const epoch = nextEpoch();
      entry = { epoch, frameId };
      frameToEpoch.set(frame, entry);
      childFrameEpochs.set(epoch, { frame, frameId });
    }
    const seedId = entry.epoch * worldIdStride + 1;
    await frame.evaluate((seed: number) => {
      const key = "__goat2_isolated_reg__";
      const existing = (globalThis as Record<string, unknown>)[key] as { elToId?: unknown; idToEl?: unknown } | undefined;
      if (!existing || !(existing.elToId instanceof WeakMap) || !(existing.idToEl instanceof Map)) {
        Object.defineProperty(globalThis, key, {
          value: { elToId: new WeakMap(), idToEl: new Map(), nextId: seed },
          enumerable: false,
          configurable: true,
          writable: true,
        });
      }
    }, seedId);
    return entry.epoch;
  };

  const childFrameForBackendId = (backendNodeId: number): { readonly frame: Frame; readonly frameId: string } | null => {
    const epoch = Math.floor(backendNodeId / worldIdStride);
    const entry = childFrameEpochs.get(epoch);
    if (!entry || entry.frame.isDetached()) return null;
    return entry;
  };

  const frameViewportOffset = async (
    frame: Frame,
  ): Promise<{ readonly x: number; readonly y: number; readonly width: number; readonly height: number } | null> => {
    try {
      const owner = await frame.frameElement();
      const box = await owner.boundingBox();
      if (!box) return null;
      return { x: Math.round(box.x), y: Math.round(box.y), width: Math.round(box.width), height: Math.round(box.height) };
    } catch {
      return null;
    }
  };

  const collectChildFrames = async (input: {
    readonly page: Page;
    readonly topUrl: string;
    readonly maxElements: number;
    readonly frames: ObservedFrame[];
    readonly elements: ObservationDraftElement[];
    readonly query?: DomObserveQuery | undefined;
  }): Promise<number> => {
    const { page, topUrl, maxElements, frames, elements, query } = input;
    const topOrigin = originOfFrameUrl(topUrl);
    const mainFrame = page.mainFrame();
    const allFrames = page.frames();
    const frameIds = new Map<Frame, string>([[mainFrame, "main"]]);
    const resolvedOrigins = new Map<Frame, string | null>([[mainFrame, topOrigin]]);
    const omittedFrames = new Set<Frame>();
    let childSeq = 0;
    let observedCrossOrigin = 0;
    let omittedCap = 0;

    for (const frame of allFrames) {
      if (frame === mainFrame || frame.isDetached()) continue;
      childSeq += 1;
      frameIds.set(frame, `frame-${childSeq}`);
    }

    const resolveEffectiveOrigin = (frame: Frame, visiting: Set<Frame>): string | null => {
      if (resolvedOrigins.has(frame)) return resolvedOrigins.get(frame) ?? null;
      if (frame === mainFrame) return topOrigin;
      if (frame.isDetached() || omittedFrames.has(frame) || visiting.has(frame)) {
        resolvedOrigins.set(frame, null);
        return null;
      }
      const parent = frame.parentFrame();
      if (!parent || omittedFrames.has(parent)) {
        resolvedOrigins.set(frame, null);
        return null;
      }
      visiting.add(frame);
      const parentOrigin = resolveEffectiveOrigin(parent, visiting);
      visiting.delete(frame);
      if (parentOrigin === null) {
        resolvedOrigins.set(frame, null);
        return null;
      }
      const url = frame.url();
      const inherited = isInheritedFrameUrl(url);
      const effectiveOrigin = inherited ? parentOrigin : originOfFrameUrl(url);
      if (effectiveOrigin === null) {
        resolvedOrigins.set(frame, null);
        return null;
      }
      if (
        effectiveOrigin !== topOrigin &&
        (isSensitiveOopifOrigin(effectiveOrigin) || (!inherited && isSensitiveOopifOrigin(url)))
      ) {
        resolvedOrigins.set(frame, null);
        return null;
      }
      resolvedOrigins.set(frame, effectiveOrigin);
      return effectiveOrigin;
    };

    for (const frame of allFrames) {
      if (frame === mainFrame || frame.isDetached()) continue;
      const fid = frameIds.get(frame) ?? `frame-${++childSeq}`;
      const parent = frame.parentFrame();
      const parentFrameId = parent ? (frameIds.get(parent) ?? "main") : "main";
      let depth = 0;
      let cursor = parent;
      while (cursor && depth <= MAX_OBSERVED_FRAME_DEPTH + 1) {
        depth += 1;
        cursor = cursor.parentFrame();
      }
      const fUrl = frame.url();
      const inherited = isInheritedFrameUrl(fUrl);
      const effectiveOrigin = resolveEffectiveOrigin(frame, new Set());
      const isCrossOrigin = effectiveOrigin !== topOrigin;

      if (
        depth > MAX_OBSERVED_FRAME_DEPTH ||
        topOrigin === null ||
        effectiveOrigin === null ||
        (parent !== null && omittedFrames.has(parent)) ||
        (isCrossOrigin && observedCrossOrigin >= MAX_OBSERVED_CHILD_FRAMES)
      ) {
        omittedFrames.add(frame);
        resolvedOrigins.set(frame, null);
        frames.push({ frameId: fid, parentFrameId, omitted: "cross_origin" });
        continue;
      }
      const box = await frameViewportOffset(frame);
      if (isCrossOrigin && box !== null && (box.width < CROSS_ORIGIN_MIN_EDGE || box.height < CROSS_ORIGIN_MIN_EDGE)) {
        omittedFrames.add(frame);
        resolvedOrigins.set(frame, null);
        frames.push({ frameId: fid, parentFrameId, omitted: "cross_origin" });
        continue;
      }
      const remainingBudget = Math.max(0, maxElements - elements.length);
      if (remainingBudget === 0) {
        frames.push({ frameId: fid, parentFrameId, url: inherited ? (fUrl || "about:blank") : fUrl });
        continue;
      }
      try {
        await ensureRegistry(frame, fid);
        const childRaw = (await frame.evaluate(
          `${DOM_OBSERVE_SCRIPT}(${JSON.stringify({
            maxElements: remainingBudget,
            frameId: fid,
            offsetX: box?.x ?? 0,
            offsetY: box?.y ?? 0,
            skipInlineIframes: true,
            query,
          })})`,
        )) as RawObserveResult | null;
        if (isCrossOrigin) observedCrossOrigin += 1;
        frames.push({ frameId: fid, parentFrameId, url: inherited ? (fUrl || "about:blank") : fUrl });
        if (childRaw && Array.isArray(childRaw.elements)) {
          for (const el of childRaw.elements) elements.push(el);
        }
        if (childRaw && typeof childRaw.omittedCap === "number" && childRaw.omittedCap > 0) {
          omittedCap += childRaw.omittedCap;
        }
      } catch {
        omittedFrames.add(frame);
        resolvedOrigins.set(frame, null);
        frames.push({ frameId: fid, parentFrameId, omitted: "cross_origin" });
      }
    }
    return omittedCap;
  };

  return { clear, childFrameForBackendId, frameViewportOffset, collectChildFrames };
}
