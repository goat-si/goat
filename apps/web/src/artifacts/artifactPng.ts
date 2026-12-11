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
