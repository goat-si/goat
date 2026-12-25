// GOAT Artifacts P1-D: a live visual as a standalone HTML document for "Save as artifact". The fragment is put into the
// same live-visual shell the chat draws it in (kit CSS, theme tokens, the bootstrap that runs its scripts), applied once
// as a final patch when the page loads, with the chart runtime when the fragment uses it. The artifact render route
// serves it under the Visualize sandbox CSP, as the chat's frame does.
import type { HtmlRenderTheme } from "@goat2/client/html-render";
import { buildLiveVisualShellHtml } from "~/lib/liveVisual/liveVisualShellDocument";

/** JSON for an inline <script>: nothing inside can close the script element or open a comment. */
export function inlineScriptJson(value: unknown): string {
  return JSON.stringify(value)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

export function standaloneLiveVisualHtml(fragment: string, title: string, theme: HtmlRenderTheme | undefined, runtimeJs?: string): string {
  const shell = buildLiveVisualShellHtml(theme);
  const patch = { html: fragment, isFinal: true, seq: 1, ...(runtimeJs ? { runtimeJs } : {}) };
  const apply = "<script>(function(){var p=" + inlineScriptJson(patch) + ";function go(){if(typeof window.__goatVizPatch===\"function\")window.__goatVizPatch(p);}if(document.readyState===\"loading\")document.addEventListener(\"DOMContentLoaded\",go);else go();})();</script>";
  const titleTag = "<title>" + title.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;" })[c] ?? c) + "</title>";
  return shell.replace("<head>", "<head>" + titleTag).replace("</body>", apply + "</body>");
}

/** The standalone document, with the chart runtime loaded only when the fragment needs it. */
export async function buildLiveVisualArtifactHtml(fragment: string, title: string, theme: HtmlRenderTheme | undefined): Promise<string> {
  const mod = await import("~/lib/liveVisual/vizChartRuntimeLazy");
  const rewritten = mod.rewriteExternalChartScripts(fragment);
  const runtimeJs = mod.needsChartRuntime(fragment) ? mod.loadVizChartRuntime() : undefined;
  return standaloneLiveVisualHtml(rewritten, title, theme, runtimeJs);
}
