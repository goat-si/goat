/** Copy the rendered colors and typography so SVG variables survive outside the page. */
export function serializeRenderedSvg(source: SVGElement): string {
  const clone = source.cloneNode(true) as SVGElement;
  const originals = [source, ...source.querySelectorAll<SVGElement>("*")];
  const copies = [clone, ...clone.querySelectorAll<SVGElement>("*")];
  const properties = ["color", "fill", "fill-opacity", "stroke", "stroke-width", "stroke-opacity", "opacity", "font-family", "font-size", "font-weight", "text-anchor"];
  originals.forEach((element, index) => {
    const target = copies[index];
    if (!target) return;
    const style = getComputedStyle(element);
    for (const property of properties) target.style.setProperty(property, style.getPropertyValue(property));
  });
  const bounds = source.getBoundingClientRect();
  if (bounds.width > 0 && bounds.height > 0) { clone.setAttribute("width", String(bounds.width)); clone.setAttribute("height", String(bounds.height)); }
  clone.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  return new XMLSerializer().serializeToString(clone);
}

/** Rasterize a rendered SVG at twice its intrinsic dimensions. Errors propagate to the viewer. */
export async function downloadArtifactPng(svg: string, title: string): Promise<void> {
  const source = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml;charset=utf-8" }));
  try {
    const image = new Image();
    await new Promise<void>((resolve, reject) => { image.onload = () => resolve(); image.onerror = () => reject(new Error("SVG could not be rendered.")); image.src = source; });
    if (!image.naturalWidth || !image.naturalHeight) throw new Error("SVG has no dimensions.");
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth * 2; canvas.height = image.naturalHeight * 2;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Canvas is unavailable.");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    const blob = await new Promise<Blob>((resolve, reject) => canvas.toBlob((value) => value ? resolve(value) : reject(new Error("PNG could not be created.")), "image/png"));
    const output = URL.createObjectURL(blob);
    try { const link = document.createElement("a"); link.href = output; link.download = (title.trim().replace(/[\\/:*?"<>|\u0000-\u001f]/g, "-") || "artifact") + ".png"; link.click(); }
    finally { URL.revokeObjectURL(output); }
  } finally { URL.revokeObjectURL(source); }
}
