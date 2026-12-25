// Pure presentation rules of the artifact viewer (owner 2026-12-12 polish): what a kind's Preview draws, the Code view's
// language, its line count,
// the canvas zoom steps for SVG and Mermaid, and which kinds compare side by side.

const EXTENSION_LANGUAGES: Readonly<Record<string, string>> = {
  ts: "ts", mts: "ts", cts: "ts", tsx: "tsx", js: "js", mjs: "js", cjs: "js", jsx: "jsx",
  py: "python", rs: "rust", go: "go", rb: "ruby", java: "java", kt: "kotlin", kts: "kotlin", swift: "swift",
  c: "c", h: "c", cc: "cpp", cpp: "cpp", hpp: "cpp", cs: "csharp", php: "php", scala: "scala",
  sh: "bash", bash: "bash", zsh: "bash", fish: "fish", ps1: "powershell",
  json: "json", jsonc: "jsonc", yaml: "yaml", yml: "yaml", toml: "toml", xml: "xml", ini: "ini",
  css: "css", scss: "scss", less: "less", html: "html", htm: "html", vue: "vue", svelte: "svelte",
  md: "markdown", mdx: "mdx", sql: "sql", graphql: "graphql", gql: "graphql", proto: "proto",
  dockerfile: "docker", lua: "lua", dart: "dart", ex: "elixir", exs: "elixir", zig: "zig",
};

/** The highlighter language of an artifact's source: a code artifact's comes from its title's extension. */
export function artifactCodeLanguage(kind: string, title: string): string {
  switch (kind) {
    case "html": return "html";
    case "markdown": return "markdown";
    case "svg": return "xml";
    case "mermaid": return "mermaid";
    case "chart_json": return "json";
    default: {
      const dot = title.lastIndexOf(".");
      const extension = dot > 0 ? title.slice(dot + 1).toLowerCase() : title.toLowerCase() === "dockerfile" ? "dockerfile" : "";
      return EXTENSION_LANGUAGES[extension] ?? "text";
    }
  }
}

/** Lines of a source text as an editor counts them (a final newline does not start another line). */
export function artifactLineCount(text: string): number {
  if (text === "") return 0;
  const lines = text.split(/\r\n|\n|\r/);
  return lines.at(-1) === "" ? lines.length - 1 : lines.length;
}

/** Zoom stops of the SVG and Mermaid canvas. */
export const CANVAS_ZOOM_STEPS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4] as const;
export const CANVAS_ZOOM_MIN: number = CANVAS_ZOOM_STEPS[0];
export const CANVAS_ZOOM_MAX: number = CANVAS_ZOOM_STEPS[8];

/** The next zoom stop in a direction (a zoom between stops moves to the nearest stop that way), or 100% on reset. */
export function canvasZoom(current: number, direction: "in" | "out" | "reset"): number {
  if (direction === "reset") return 1;
  if (direction === "in") return CANVAS_ZOOM_STEPS.find((step) => step > current + 1e-9) ?? CANVAS_ZOOM_MAX;
  return [...CANVAS_ZOOM_STEPS].reverse().find((step) => step < current - 1e-9) ?? CANVAS_ZOOM_MIN;
}

/**
 * Kinds whose two versions can be read side by side as previews. Code compares line by line only, and so does HTML:
 * the host keeps one live render per artifact and connection (goat2-host-assets artifact_render generation), so a
 * second frame of the same artifact would cut the first one's storage bridge.
 */
export function comparesVisually(kind: string): boolean {
  return kind === "markdown" || kind === "svg" || kind === "mermaid" || kind === "chart_json";
}


/** A Markdown fence long enough that no run of backticks inside the text can close it. */
export function fenced(text: string, language: string): string {
  let longest = 2;
  for (const run of text.match(/\x60+/g) ?? []) longest = Math.max(longest, run.length);
  const fence = "\x60".repeat(longest + 1);
  return fence + language + "\n" + text + (text.endsWith("\n") ? "" : "\n") + fence;
}

/** What the Preview tab draws for a kind that is not a frame (P1-C: the shell draws every kind but html). */
export function previewMarkdown(kind: string, text: string): string | null {
  switch (kind) {
    case "markdown": return text;
    case "mermaid": return fenced(text, "mermaid");
    case "chart_json": return fenced(text, "chart-json");
    case "code": return fenced(text, "");
    default: return null;
  }
}

export function svgDataUrl(text: string): string {
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(text);
}
