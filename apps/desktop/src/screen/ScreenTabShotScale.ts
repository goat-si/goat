// The scale of a tab's newest screenshot: how its pixels map to the page the next input goes to.
//
// The host converts a pixel of whatever picture the agent looked at into pixels of the newest capture. A capture belongs
// to one document: after a navigation its pixels name nothing, so they are refused and never taken for page points.
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { zoomedViewport, type CaptureViewport } from "../preview/screencastCrop.ts";

interface ScreenshotScaleEntry {
  readonly generation: number;
  readonly surface: number | null | undefined;
  readonly scaleX: number;
  readonly scaleY: number;
  readonly offsetX: number;
  readonly offsetY: number;
}

export interface PointWithSpace {
  readonly x: number;
  readonly y: number;
  readonly observationId?: string;
  readonly regionId?: string;
  readonly coordinateSpace?: "css" | "screenshot";
}

type Point = { readonly x: number; readonly y: number };

const screenshotScales = new WeakMap<AutomationPort, Map<string, ScreenshotScaleEntry>>();

/** Remembers a capture's scale. width and height are the whole capture's, also when only a region of it was sent. */
export function recordScreenshotScale(
  port: AutomationPort,
  tabRef: AgentTabRef,
  width: number,
  height: number,
  cssWidth?: number,
  cssHeight?: number,
  visualViewport?: CaptureViewport,
): void {
  const zoomed = zoomedViewport(visualViewport);
  const shownWidth = zoomed?.width ?? cssWidth;
  const shownHeight = zoomed?.height ?? cssHeight;
  let byTab = screenshotScales.get(port);
  if (!byTab) {
    byTab = new Map();
    screenshotScales.set(port, byTab);
  }
  byTab.set(tabRef.tabId, {
    generation: tabRef.generation,
    surface: port.surfaceOf?.(tabRef),
    scaleX: shownWidth !== undefined && shownWidth > 0 && width > 0 ? width / shownWidth : 1,
    scaleY: shownHeight !== undefined && shownHeight > 0 && height > 0 ? height / shownHeight : 1,
    offsetX: zoomed?.offsetX ?? 0,
    offsetY: zoomed?.offsetY ?? 0,
  });
}

function mapScreenshotPoint(port: AutomationPort, tabRef: AgentTabRef, point: PointWithSpace, includeOffset: boolean): Point | null {
  const isShot = point.coordinateSpace === "screenshot" || (point.observationId !== undefined && point.regionId !== undefined);
  if (!isShot) return { x: point.x, y: point.y };
  const entry = screenshotScales.get(port)?.get(tabRef.tabId);
  if (!entry || entry.generation !== tabRef.generation || entry.surface !== port.surfaceOf?.(tabRef)) return null;
  return {
    x: Math.round(point.x / entry.scaleX + (includeOffset ? entry.offsetX : 0)),
    y: Math.round(point.y / entry.scaleY + (includeOffset ? entry.offsetY : 0)),
  };
}

/**
 * Visual-viewport CSS coordinates for Input.dispatchMouseEvent (Chromium adds the visualViewport offset internally), or
 * null for a screenshot pixel of an earlier page.
 */
export function toCssPoint(port: AutomationPort, tabRef: AgentTabRef, point: PointWithSpace): Point | null {
  return mapScreenshotPoint(port, tabRef, point, false);
}

/** Layout-viewport CSS coordinates for hit-testing getBoundingClientRect() / observation bounds under pinch-zoom. */
export function toLayoutCssPoint(port: AutomationPort, tabRef: AgentTabRef, point: PointWithSpace): Point | null {
  return mapScreenshotPoint(port, tabRef, point, true);
}
