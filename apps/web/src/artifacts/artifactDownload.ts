/** A native, safe extension; code titles may name the source language. */
export function artifactExtension(kind: string, title: string): string {
  const known: Record<string, string> = { html: ".html", markdown: ".md", svg: ".svg", mermaid: ".mmd", chart_json: ".json" };
  if (known[kind]) return known[kind];
  if (kind === "code") {
    const extension = title.match(/\.([a-zA-Z0-9]{1,10})$/)?.[1];
    if (extension) return "." + extension.toLowerCase();
  }
  return ".txt";
}

export function artifactFilename(kind: string, title: string): string {
  const ext = artifactExtension(kind, title);
  const name = title.trim().replace(/[\\/:*?"<>|\u0000-\u001f]/g, "-") || "artifact";
  return name.toLowerCase().endsWith(ext) ? name : name + ext;
}
