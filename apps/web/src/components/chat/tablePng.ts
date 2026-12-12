import { webT } from "../../i18n/index.ts";
// Seam (lane F, wp7 / Wave 3-3): ported from v1 apps/web/src/components/chat/tablePng.ts @916b5cc.
// Paints a rendered HTMLTableElement directly onto a 2D canvas (no SVG <foreignObject>, no compression worker)
// and encodes a real PNG Blob for MarkdownTable's "Copy as PNG" action.
// Listed in docs/PROVENANCE.md (v1 bridge table).

const MARGIN = 16;
const MAX_SCALE = 3;
const MAX_CANVAS_AREA = 16_777_216;
const MAX_CANVAS_SIDE = 16_384;
const ELLIPSIS = "…";
const UNBOUNDED = 1e6;

interface Box {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

type DrawOp =
  | { kind: "fill"; box: Box; color: string; radius: number; alpha: number }
  | { kind: "stroke"; box: Box; color: string; width: number; radius: number; alpha: number }
  | {
      kind: "text";
      text: string;
      x: number;
      y: number;
      font: string;
      color: string;
      direction: CanvasDirection;
      letterSpacing: string;
      alpha: number;
    }
  | { kind: "image"; box: Box; image: Promise<CanvasImageSource | null>; alpha: number }
  | { kind: "clip"; box: Box }
  | { kind: "unclip" };

interface EllipsisState {
  readonly right: number;
  done: boolean;
}

interface Scope {
  readonly style: CSSStyleDeclaration;
  readonly alpha: number;
  readonly inline: boolean;
  readonly decorations: readonly CSSStyleDeclaration[];
  readonly ellipsis: EllipsisState | null;
}

const PRESERVED_SPACES = /^(?:pre|pre-wrap|break-spaces)$/;

function isTransparent(color: string): boolean {
  return !color || color === "transparent" || /^rgba\(.*,\s*0(?:\.0+)?\)$/.test(color);
}

function isOpaque(color: string): boolean {
  return !color.startsWith("rgba(") && !color.includes("/");
}

function canvasFont(style: CSSStyleDeclaration): string {
  const fontStyle = style.fontStyle?.startsWith("oblique") ? "oblique" : (style.fontStyle || "normal");
  const fontWeight = style.fontWeight || "400";
  const fontSize = style.fontSize || "14px";
  const fontFamily = style.fontFamily || "sans-serif";
  return `${fontStyle} ${fontWeight} ${fontSize} ${fontFamily}`;
}

function transformText(text: string, transform: string): string {
  if (transform === "uppercase") return text.toUpperCase();
  if (transform === "lowercase") return text.toLowerCase();
  if (transform === "capitalize") {
    return text.replace(
      /(^|\s)(\p{L})/gu,
      (_, space: string, letter: string) => space + letter.toUpperCase(),
    );
  }
  return text;
}

function cornerRadius(value: string, box: Box): number {
  const radius = Number.parseFloat(value) || 0;
  return value.endsWith("%") ? (Math.min(box.width, box.height) * radius) / 100 : radius;
}

function createSurface(
  width: number,
  height: number,
): { readonly canvas: HTMLCanvasElement; readonly context: CanvasRenderingContext2D } | null {
  if (typeof document === "undefined") return null;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d", { colorSpace: "srgb" }) ?? canvas.getContext("2d");
  if (!context) return null;
  return { canvas, context };
}

function isReadableImage(image: HTMLImageElement): boolean {
  const probe = createSurface(1, 1);
  if (!probe) return false;
  try {
    probe.context.drawImage(image, 0, 0, 1, 1);
    probe.context.getImageData(0, 0, 1, 1);
    return true;
  } catch {
    return false;
  }
}

function encodeCanvasPng(canvas: HTMLCanvasElement): Promise<Blob | null> {
  if (typeof canvas.toBlob === "function") {
    return new Promise<Blob | null>((resolve) => {
      try {
        canvas.toBlob((blob) => resolve(blob && blob.size > 0 ? blob : null), "image/png");
      } catch {
        resolve(null);
      }
    });
  }
  if (typeof canvas.toDataURL === "function") {
    try {
      const dataUrl = canvas.toDataURL("image/png");
      const prefix = "data:image/png;base64,";
      if (!dataUrl.startsWith(prefix)) return Promise.resolve(null);
      const base64 = dataUrl.slice(prefix.length);
      if (base64.length === 0) return Promise.resolve(null);
      const binary = atob(base64);
      if (binary.length === 0) return Promise.resolve(null);
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i += 1) {
        bytes[i] = binary.charCodeAt(i);
      }
      return Promise.resolve(new Blob([bytes], { type: "image/png" }));
    } catch {
      return Promise.resolve(null);
    }
  }
  return Promise.resolve(null);
}

function drawRoundedRectPath(
  context: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  if (typeof context.roundRect === "function") {
    context.roundRect(x, y, width, height, radius);
  } else {
    context.rect(x, y, width, height);
  }
}

function paintOps(
  context: CanvasRenderingContext2D,
  scale: number,
  ops: readonly DrawOp[],
  images: readonly (CanvasImageSource | null)[],
): void {
  context.textBaseline = "alphabetic";
  context.textAlign = "left";
  const snap = (value: number) => Math.round(value * scale) / scale;
  let font = "";
  for (const [index, op] of ops.entries()) {
    switch (op.kind) {
      case "fill": {
        context.globalAlpha = op.alpha;
        context.fillStyle = op.color;
        if (op.radius > 0) {
          context.beginPath();
          drawRoundedRectPath(context, op.box.x, op.box.y, op.box.width, op.box.height, op.radius);
          context.fill();
        } else {
          const x = snap(op.box.x);
          const y = snap(op.box.y);
          context.fillRect(
            x,
            y,
            Math.max(snap(op.box.x + op.box.width) - x, 1 / scale),
            Math.max(snap(op.box.y + op.box.height) - y, 1 / scale),
          );
        }
        break;
      }
      case "stroke": {
        const inset = op.width / 2;
        context.globalAlpha = op.alpha;
        context.strokeStyle = op.color;
        context.lineWidth = op.width;
        context.beginPath();
        drawRoundedRectPath(
          context,
          op.box.x + inset,
          op.box.y + inset,
          op.box.width - op.width,
          op.box.height - op.width,
          Math.max(op.radius - inset, 0),
        );
        context.stroke();
        break;
      }
      case "text": {
        context.globalAlpha = op.alpha;
        if (op.font !== font) {
          font = op.font;
          context.font = op.font;
        }
        context.fillStyle = op.color;
        context.direction = op.direction;
        if ("letterSpacing" in context) {
          (context as CanvasRenderingContext2D & { letterSpacing: string }).letterSpacing = op.letterSpacing;
        }
        context.fillText(op.text, op.x, op.y);
        break;
      }
      case "image": {
        const image = images[index];
        if (!image) break;
        context.globalAlpha = op.alpha;
        context.drawImage(image, op.box.x, op.box.y, op.box.width, op.box.height);
        break;
      }
      case "clip": {
        context.save();
        context.beginPath();
        context.rect(op.box.x, op.box.y, op.box.width, op.box.height);
        context.clip();
        break;
      }
      case "unclip": {
        context.restore();
        font = "";
        break;
      }
    }
  }
}

/** Paints a rendered `<table>` (and the backdrop behind it) onto a 2D canvas and encodes a PNG Blob. */
export async function renderTablePng(table: HTMLTableElement): Promise<Blob> {
  if (!table.isConnected) throw new Error(webT("chat.tableRemoved"));
  const bounds = table.getBoundingClientRect();
  const width = bounds.width + MARGIN * 2;
  const height = bounds.height + MARGIN * 2;
  const dpr = typeof window !== "undefined" ? Math.max(window.devicePixelRatio || 1, 1) : 1;
  const scale = Math.min(
    dpr,
    MAX_SCALE,
    MAX_CANVAS_SIDE / Math.max(width, 1),
    MAX_CANVAS_SIDE / Math.max(height, 1),
    Math.sqrt(MAX_CANVAS_AREA / Math.max(width * height, 1)),
  );
  const surface = createSurface(
    Math.max(1, Math.floor(width * scale)),
    Math.max(1, Math.floor(height * scale)),
  );
  if (!surface) throw new Error(webT("chat.tableCanvasUnavailable"));
  const { canvas, context } = surface;

  const originX = bounds.left - MARGIN;
  const originY = bounds.top - MARGIN;
  const toBox = (rect: DOMRect): Box => ({
    x: rect.left - originX,
    y: rect.top - originY,
    width: rect.width,
    height: rect.height,
  });

  const blockOps: DrawOp[] = [];
  const contentOps: DrawOp[] = [];
  const range = document.createRange();
  const fontMetrics = new Map<string, { ascent: number; descent: number }>();
  let graphemes: Intl.Segmenter | undefined;

  const metricsFor = (font: string, fontSizePx: number) => {
    let metrics = fontMetrics.get(font);
    if (!metrics) {
      context.font = font;
      const measured = context.measureText("x");
      const ascent =
        typeof measured.fontBoundingBoxAscent === "number" && Number.isFinite(measured.fontBoundingBoxAscent)
          ? measured.fontBoundingBoxAscent
          : fontSizePx * 0.8;
      const descent =
        typeof measured.fontBoundingBoxDescent === "number" && Number.isFinite(measured.fontBoundingBoxDescent)
          ? measured.fontBoundingBoxDescent
          : fontSizePx * 0.2;
      metrics = { ascent, descent };
      fontMetrics.set(font, metrics);
    }
    return metrics;
  };

  const baselineIn = (rect: DOMRect, font: string, fontSizePx: number) => {
    const { ascent, descent } = metricsFor(font, fontSizePx);
    return rect.top - originY + (rect.height - ascent - descent) / 2 + ascent;
  };

  const paintBox = (rect: DOMRect, style: CSSStyleDeclaration, alpha: number, ops: DrawOp[]) => {
    const box = toBox(rect);
    if (box.width <= 0 || box.height <= 0) return;
    const radius = cornerRadius(style.borderTopLeftRadius || "0", box);
    if (!isTransparent(style.backgroundColor)) {
      ops.push({ kind: "fill", box, color: style.backgroundColor, radius, alpha });
    }
    const sides = (["Top", "Right", "Bottom", "Left"] as const).map((side) => ({
      side,
      width:
        style[`border${side}Style`] === "none" || style[`border${side}Style`] === "hidden"
          ? 0
          : Number.parseFloat(style[`border${side}Width`]) || 0,
      color: style[`border${side}Color`],
    }));
    const [first] = sides;
    if (
      radius > 0 &&
      first &&
      sides.every((side) => side.width === first.width && side.color === first.color)
    ) {
      if (first.width > 0 && !isTransparent(first.color)) {
        ops.push({ kind: "stroke", box, color: first.color, width: first.width, radius, alpha });
      }
      return;
    }
    for (const { side, width: lineWidth, color } of sides) {
      if (lineWidth <= 0 || isTransparent(color)) continue;
      const edge: Box =
        side === "Top"
          ? { ...box, height: lineWidth }
          : side === "Bottom"
            ? { ...box, y: box.y + box.height - lineWidth, height: lineWidth }
            : side === "Left"
              ? { ...box, width: lineWidth }
              : { ...box, x: box.x + box.width - lineWidth, width: lineWidth };
      ops.push({ kind: "fill", box: edge, color, radius: 0, alpha });
    }
  };

  const pushText = (text: string, rect: DOMRect, scope: Scope) => {
    const { style } = scope;
    const font = canvasFont(style);
    const fontSizePx = Number.parseFloat(style.fontSize) || 14;
    contentOps.push({
      kind: "text",
      text: transformText(text, style.textTransform),
      x: rect.left - originX,
      y: baselineIn(rect, font, fontSizePx),
      font,
      color: style.color || "#0D0D0D",
      direction: style.direction === "rtl" ? "rtl" : "ltr",
      letterSpacing: !style.letterSpacing || style.letterSpacing === "normal" ? "0px" : style.letterSpacing,
      alpha: scope.alpha,
    });
  };

  const pushBrokenWord = (node: Text, offset: number, word: string, scope: Scope) => {
    graphemes ??= new Intl.Segmenter(undefined, { granularity: "grapheme" });
    let runStart = 0;
    let runRect: DOMRect | null = null;
    for (const { segment, index } of graphemes.segment(word)) {
      range.setStart(node, offset + index);
      range.setEnd(node, offset + index + segment.length);
      const rect = range.getBoundingClientRect();
      if (runRect && Math.abs(rect.top - runRect.top) < 1) continue;
      if (runRect && index > runStart) pushText(word.slice(runStart, index), runRect, scope);
      runStart = index;
      runRect = rect;
    }
    if (runRect && runStart < word.length) pushText(word.slice(runStart), runRect, scope);
  };

  const pushTruncated = (node: Text, start: number, end: number, scope: Scope, right: number) => {
    context.font = canvasFont(scope.style);
    const limit = right - context.measureText(ELLIPSIS).width;
    range.setStart(node, start);
    let low = start;
    let high = end;
    let fitRight = 0;
    while (low < high) {
      const middle = Math.ceil((low + high) / 2);
      range.setEnd(node, middle);
      const rect = range.getBoundingClientRect();
      if (rect.right <= limit) {
        low = middle;
        fitRight = rect.right;
      } else {
        high = middle - 1;
      }
    }
    if (low > start && /[\uD800-\uDBFF]/.test(node.data[low - 1] ?? "")) low -= 1;
    range.setEnd(node, Math.max(low, start + 1));
    const lineRect = range.getBoundingClientRect();
    const text = node.data.slice(start, low).trimEnd();
    if (text) pushText(text, lineRect, scope);
    else fitRight = lineRect.left;
    const markRect = {
      left: fitRight,
      top: lineRect.top,
      width: 0,
      height: lineRect.height,
      right: fitRight,
      bottom: lineRect.bottom,
      x: fitRight,
      y: lineRect.top,
      toJSON: () => ({}),
    } as DOMRect;
    pushText(ELLIPSIS, markRect, scope);
  };

  const pushDecorations = (rects: DOMRectList | readonly DOMRect[], scope: Scope) => {
    if (!scope.decorations.length) return;
    const font = canvasFont(scope.style);
    const fontSize = Number.parseFloat(scope.style.fontSize) || 14;
    const { ascent } = metricsFor(font, fontSize);
    for (const decoration of scope.decorations) {
      const thickness = Math.max(
        1,
        Number.parseFloat(decoration.textDecorationThickness) || fontSize / 16,
      );
      const lines = decoration.textDecorationLine.split(" ");
      for (const rect of Array.from(rects)) {
        const baseline = baselineIn(rect, font, fontSize);
        for (const line of lines) {
          const y =
            line === "underline"
              ? baseline + fontSize * 0.1
              : line === "line-through"
                ? baseline - fontSize * 0.28
                : line === "overline"
                  ? baseline - ascent
                  : null;
          if (y === null) continue;
          contentOps.push({
            kind: "fill",
            box: {
              x: rect.left - originX,
              y: y - thickness / 2,
              width: rect.width,
              height: thickness,
            },
            color: decoration.textDecorationColor || scope.style.color || "#0D0D0D",
            radius: 0,
            alpha: scope.alpha,
          });
        }
      }
    }
  };

  const visitText = (node: Text, scope: Scope) => {
    const { style } = scope;
    if (style.visibility && style.visibility !== "visible") return;
    const data = node.data;
    const start = data.search(/\S/);
    if (start < 0) return;
    const end = data.trimEnd().length;
    range.setStart(node, start);
    range.setEnd(node, end);
    const rects = typeof range.getClientRects === "function" ? Array.from(range.getClientRects()) : [];
    const [firstRect] = rects;
    if (!firstRect) {
      const parentRect = node.parentElement?.getBoundingClientRect();
      if (parentRect && parentRect.width > 0 && parentRect.height > 0) {
        const slice = data.slice(start, end);
        const text = PRESERVED_SPACES.test(style.whiteSpace)
          ? slice
          : slice.replace(/[ \t\n\r\f]+/g, " ");
        pushText(text, parentRect, scope);
      }
      return;
    }
    const { ellipsis } = scope;
    if (ellipsis?.done) return;

    const slice = data.slice(start, end);
    const text = PRESERVED_SPACES.test(style.whiteSpace)
      ? slice
      : slice.replace(/[ \t\n\r\f]+/g, " ");
    if (
      ellipsis &&
      style.direction !== "rtl" &&
      rects.some((rect) => rect.right > ellipsis.right + 0.5) &&
      rects.every((rect) => Math.abs(rect.top - firstRect.top) < 1)
    ) {
      ellipsis.done = true;
      pushTruncated(node, start, end, scope, ellipsis.right);
    } else if (rects.length === 1 && !/[\t\n\r\f]/.test(text)) {
      pushText(text, firstRect, scope);
    } else {
      for (const match of slice.matchAll(/\S+/g)) {
        const wordStart = start + match.index;
        range.setStart(node, wordStart);
        range.setEnd(node, wordStart + match[0].length);
        const wordRects = Array.from(range.getClientRects());
        const [wordRect] = wordRects;
        if (!wordRect) continue;
        if (wordRects.length === 1) pushText(match[0], wordRect, scope);
        else pushBrokenWord(node, wordStart, match[0], scope);
      }
    }
    pushDecorations(rects, scope);
  };

  const visitImage = (image: HTMLImageElement, style: CSSStyleDeclaration, alpha: number) => {
    if (!image.complete || image.naturalWidth === 0) return;
    let source: Promise<CanvasImageSource | null> = Promise.resolve(image);
    if (!isReadableImage(image)) {
      const corsImage = new Image();
      corsImage.crossOrigin = "anonymous";
      corsImage.src = image.currentSrc || image.src;
      source = corsImage.decode().then(
        () => (isReadableImage(corsImage) ? corsImage : null),
        () => null,
      );
    }
    const rect = image.getBoundingClientRect();
    const inset = (side: "Top" | "Right" | "Bottom" | "Left") =>
      (Number.parseFloat(style[`border${side}Width`]) || 0) +
      (Number.parseFloat(style[`padding${side}`]) || 0);
    const box = toBox(rect);
    contentOps.push({
      kind: "image",
      box: {
        x: box.x + inset("Left"),
        y: box.y + inset("Top"),
        width: box.width - inset("Left") - inset("Right"),
        height: box.height - inset("Top") - inset("Bottom"),
      },
      image: source,
      alpha,
    });
  };

  const visitElement = (element: Element, parent: Scope | null) => {
    const style = getComputedStyle(element);
    const clipRect = style.getPropertyValue("clip");
    if (
      style.display === "none" ||
      (style.clipPath && style.clipPath !== "none") ||
      (clipRect !== "" && clipRect !== "auto")
    ) {
      return;
    }
    const parsedOpacity = Number.parseFloat(style.opacity);
    const elementOpacity = Number.isFinite(parsedOpacity) ? parsedOpacity : 1;
    const alpha = (parent?.alpha ?? 1) * elementOpacity;
    if (alpha <= 0) return;
    const visible = !style.visibility || style.visibility === "visible";
    if (typeof SVGElement !== "undefined" && element instanceof SVGElement) return;
    if (typeof HTMLImageElement !== "undefined" && element instanceof HTMLImageElement) {
      if (visible) visitImage(element, style, alpha);
      return;
    }

    const inline = (parent?.inline ?? false) || style.display.startsWith("inline");
    if (visible) {
      const rects = typeof element.getClientRects === "function" ? Array.from(element.getClientRects()) : [];
      const boxes = rects.length > 0 ? rects : [element.getBoundingClientRect()];
      for (const rect of boxes) {
        paintBox(rect, style, alpha, inline ? contentOps : blockOps);
      }
    }

    const clipsX = Boolean(style.overflowX) && style.overflowX !== "visible";
    const clipsY = Boolean(style.overflowY) && style.overflowY !== "visible";
    let clip: Box | null = null;
    let ellipsis = parent?.ellipsis ?? null;
    if (clipsX || clipsY) {
      const box = toBox(element.getBoundingClientRect());
      const left = box.x + (Number.parseFloat(style.borderLeftWidth) || 0);
      const top = box.y + (Number.parseFloat(style.borderTopWidth) || 0);
      const right = box.x + box.width - (Number.parseFloat(style.borderRightWidth) || 0);
      const bottom = box.y + box.height - (Number.parseFloat(style.borderBottomWidth) || 0);
      clip = {
        x: clipsX ? left : -UNBOUNDED,
        y: clipsY ? top : -UNBOUNDED,
        width: clipsX ? right - left : UNBOUNDED * 2,
        height: clipsY ? bottom - top : UNBOUNDED * 2,
      };
      blockOps.push({ kind: "clip", box: clip });
      contentOps.push({ kind: "clip", box: clip });
      if (clipsX && style.textOverflow === "ellipsis") {
        const contentRight = right - (Number.parseFloat(style.paddingRight) || 0);
        ellipsis = { right: contentRight + originX, done: false };
      }
    }
    const scope: Scope = {
      style,
      alpha,
      inline,
      decorations:
        !style.textDecorationLine || style.textDecorationLine === "none"
          ? (parent?.decorations ?? [])
          : [...(parent?.decorations ?? []), style],
      ellipsis,
    };
    for (const child of Array.from(element.childNodes)) {
      if (child.nodeType === 1) visitElement(child as Element, scope);
      else if (child.nodeType === 3) visitText(child as Text, scope);
    }
    if (clip) {
      blockOps.push({ kind: "unclip" });
      contentOps.push({ kind: "unclip" });
    }
  };

  const backdrops: string[] = [];
  for (let element = table.parentElement; element; element = element.parentElement) {
    const color = getComputedStyle(element).backgroundColor;
    if (isTransparent(color)) continue;
    backdrops.push(color);
    if (isOpaque(color)) break;
  }

  visitElement(table, null);

  const images = await Promise.all(
    contentOps.map((op) => (op.kind === "image" ? op.image : null)),
  );

  context.fillStyle = "#fff";
  context.fillRect(0, 0, canvas.width, canvas.height);
  for (let i = backdrops.length - 1; i >= 0; i -= 1) {
    const backdrop = backdrops[i];
    if (backdrop === undefined) continue;
    context.fillStyle = backdrop;
    context.fillRect(0, 0, canvas.width, canvas.height);
  }
  context.scale(scale, scale);
  paintOps(context, scale, blockOps, []);
  paintOps(context, scale, contentOps, images);

  const blob = await encodeCanvasPng(canvas);
  if (!blob) throw new Error(webT("chat.tableEncodeFailed"));
  return blob;
}
