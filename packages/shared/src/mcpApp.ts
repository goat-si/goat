// Moved to @goat2/client (Cut 2B): the web seam imports it from there; v1 callers keep this path.
import { GOAT_MCP_APP_OUTPUT_KEY } from "@goat2/contracts/legacyT3Names";
import {
  MCP_APP_COLOR_SCHEME_PARAM,
  MCP_APP_RESOURCE_SCHEME,
  mcpAppContentSecurityPolicy,
  type McpAppCsp,
} from "@goat2/client/mcp-app";
import * as Predicate from "effect/Predicate";

export * from "@goat2/client/mcp-app";

/** The tool-output key an MCP App result is stored under, from the v1 contract table. */
export const MCP_APP_OUTPUT_KEY = GOAT_MCP_APP_OUTPUT_KEY;

// Only v1 tests call these, so they stay with v1 instead of shipping in @goat2/client without a caller.
export const MCP_APP_MIME_TYPE = "text/html;profile=mcp-app";

export const MCP_APP_EXTENSION_ID = "io.modelcontextprotocol/ui";

export const MCP_APP_MAX_HTML_BYTES = 5 * 1024 * 1024;

export function readMcpAppResourceUri(meta: unknown): string | undefined {
  if (!Predicate.isObject(meta)) return undefined;
  const nested = Predicate.isObject(meta.ui) ? meta.ui.resourceUri : undefined;
  const uri = nested ?? meta["ui/resourceUri"];
  return typeof uri === "string" && uri.startsWith(MCP_APP_RESOURCE_SCHEME) ? uri : undefined;
}

export function mcpAppToolCallableByApp(meta: unknown): boolean {
  const visibility =
    Predicate.isObject(meta) && Predicate.isObject(meta.ui) ? meta.ui.visibility : undefined;
  return !Array.isArray(visibility) || visibility.includes("app");
}

/** The route's sandbox header keeps origins opaque; the document CSP can only tighten it. */
export function injectMcpAppCsp(html: string, csp: McpAppCsp | undefined): string {
  const meta = `<meta http-equiv="Content-Security-Policy" content="${escapeAttribute(
    mcpAppContentSecurityPolicy(csp),
  )}">`;
  // Insert after the doctype to preserve standards mode; the parser moves it into the head.
  const doctype = /^\uFEFF?\s*<!doctype[^>]*>/i.exec(html);
  return doctype
    ? `${doctype[0]}${meta}${html.slice(doctype[0].length)}`
    : `<!doctype html>${meta}${html}`;
}

/** Opaque origins require authenticating bridge messages by parent window. */
export function injectMcpAppThemeBootstrap(html: string): string {
  const script = `<script>
(() => {
  try {
    const initial = new URLSearchParams(location.search).get(${JSON.stringify(MCP_APP_COLOR_SCHEME_PARAM)});
    if (initial === "light" || initial === "dark") {
      // A meta tag, unlike an inline style, survives the app's own <html style> attribute.
      const meta = document.createElement("meta");
      meta.name = "color-scheme";
      meta.content = initial;
      document.head.append(meta);
    }
  } catch {}
  window.addEventListener("message", (event) => {
    if (event.source !== window.parent) return;
    const message = event.data;
    if (!message || message.jsonrpc !== "2.0") return;
    const theme = message.method === "ui/notifications/host-context-changed"
      ? message.params?.theme
      : message.id !== undefined && message.method === undefined
        ? message.result?.hostContext?.theme
        : undefined;
    if (theme === "light" || theme === "dark") {
      document.documentElement.style.colorScheme = theme;
    }
  });
})();
</script>`;
  const prefix =
    /^\uFEFF?\s*<!doctype[^>]*>\s*(?:<meta\s+http-equiv="Content-Security-Policy"[^>]*>)?/i.exec(
      html,
    );
  return prefix
    ? `${prefix[0]}${script}${html.slice(prefix[0].length)}`
    : `<!doctype html>${script}${html}`;
}

/** Opaque documents throw on cookie reads; analytics startup often expects an empty string instead. */
export function injectMcpAppCookieBootstrap(html: string): string {
  const bootstrap = `<script>(function(){try{void document.cookie;}catch(error){if(error&&error.name==="SecurityError"){Object.defineProperty(document,"cookie",{configurable:true,get:function(){return "";},set:function(){}});}}})();</script>`;
  // Preserve captured CSP ahead of executable code, including this bootstrap.
  const prefix =
    /^(?:\uFEFF?\s*<!doctype[^>]*>\s*)?(?:<meta http-equiv="Content-Security-Policy" content="[^"]*">)?/i.exec(
      html,
    )![0];
  return `${prefix}${bootstrap}${html.slice(prefix.length)}`;
}

const escapeAttribute = (value: string) =>
  value.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
