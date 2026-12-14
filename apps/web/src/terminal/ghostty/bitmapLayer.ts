/**
 * Drawer measurement and split-pane interactions use one public canvas per
 * terminal. Keep auxiliary bitmaps private, isolated from document canvas
 * selectors and intrinsic sizing rules. Only the host participates in layout.
 */
export function bitmapLayer(canvas: HTMLCanvasElement, className: string): HTMLDivElement {
  const host = document.createElement("div");
  host.className = className;
  host.setAttribute("aria-hidden", "true");
  host.hidden = true;
  canvas.style.display = "block";
  host.attachShadow({ mode: "closed" }).append(canvas);
  return host;
}
