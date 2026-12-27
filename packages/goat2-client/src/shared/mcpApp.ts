// Moved from packages/v1 shared (Cut 2B): MCP App references, their sandbox policy and frame helpers, shared by the
// web and the phone. The tool-output key stays in @goat2/shared with the contract table that names it.
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "../sandboxHardening.ts";

/** A non-null, non-array object, read key by key (effect's Predicate.isObject). */
function isObject(value: unknown): value is { [key: PropertyKey]: unknown } {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export const MCP_APP_PROTOCOL_VERSION = "2026-01-26";
export const MCP_APP_RESOURCE_SCHEME = "ui://";
/** Frame URL query parameter carrying the host's color scheme before `ui/initialize`. */
export const MCP_APP_COLOR_SCHEME_PARAM = "goat-color-scheme";

const MCP_APP_MIN_HEIGHT = 80;
export const MCP_APP_DEFAULT_HEIGHT = 320;
export const MCP_APP_MAX_HEIGHT = 2000;
const MAX_DOMAINS = 32;
const MAX_DOMAIN_LENGTH = 256;
const MAX_NAME_LENGTH = 256;
const MAX_RESOURCE_URI_LENGTH = 4096;

export interface McpAppCsp {
  readonly connectDomains?: ReadonlyArray<string>;
  readonly resourceDomains?: ReadonlyArray<string>;
  readonly frameDomains?: ReadonlyArray<string>;
  readonly baseUriDomains?: ReadonlyArray<string>;
}

export interface McpAppPermissions {
  readonly camera?: Record<string, never>;
  readonly microphone?: Record<string, never>;
  readonly geolocation?: Record<string, never>;
  readonly clipboardWrite?: Record<string, never>;
}

export interface McpAppReference {
  readonly attachmentId: string;
  readonly server: string;
  readonly tool: string;
  readonly resourceUri: string;
  readonly csp?: McpAppCsp;
  readonly permissions?: McpAppPermissions;
  readonly prefersBorder?: boolean;
}

// Accept only scheme-qualified origins with optional subdomain wildcards to prevent policy widening.
const DOMAIN_PATTERN = /^(?:https?|wss?):\/\/(?:\*\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)*(?::\d{1,5})?$/i;

function readDomains(value: unknown): ReadonlyArray<string> | undefined {
  if (!Array.isArray(value)) return undefined;
  const domains = value
    .filter(
      (domain): domain is string =>
        typeof domain === "string" &&
        domain.length <= MAX_DOMAIN_LENGTH &&
        DOMAIN_PATTERN.test(domain),
    )
    .slice(0, MAX_DOMAINS);
  return domains.length === 0 ? undefined : domains;
}

export function readMcpAppCsp(value: unknown): McpAppCsp | undefined {
  if (!isObject(value)) return undefined;
  const csp: {
    connectDomains?: ReadonlyArray<string>;
    resourceDomains?: ReadonlyArray<string>;
    frameDomains?: ReadonlyArray<string>;
    baseUriDomains?: ReadonlyArray<string>;
  } = {};
  for (const key of [
    "connectDomains",
    "resourceDomains",
    "frameDomains",
    "baseUriDomains",
  ] as const) {
    const domains = readDomains(value[key]);
    if (domains !== undefined) csp[key] = domains;
  }
  return Object.keys(csp).length === 0 ? undefined : csp;
}

const PERMISSION_KEYS = ["camera", "microphone", "geolocation", "clipboardWrite"] as const;

export function readMcpAppPermissions(value: unknown): McpAppPermissions | undefined {
  if (!isObject(value)) return undefined;
  const permissions: Partial<Record<(typeof PERMISSION_KEYS)[number], Record<string, never>>> = {};
  for (const key of PERMISSION_KEYS) {
    if (isObject(value[key])) permissions[key] = {};
  }
  return Object.keys(permissions).length === 0 ? undefined : permissions;
}

const boundedName = (value: unknown) =>
  typeof value === "string" && value.trim() !== "" && value.length <= MAX_NAME_LENGTH
    ? value
    : undefined;

export function readMcpAppReference(value: unknown): McpAppReference | undefined {
  if (!isObject(value)) return undefined;
  const attachmentId = boundedName(value.attachmentId);
  const server = boundedName(value.server);
  const tool = boundedName(value.tool);
  const resourceUri =
    typeof value.resourceUri === "string" && value.resourceUri.length <= MAX_RESOURCE_URI_LENGTH
      ? value.resourceUri
      : undefined;
  if (
    attachmentId === undefined ||
    server === undefined ||
    tool === undefined ||
    resourceUri === undefined ||
    !resourceUri.startsWith(MCP_APP_RESOURCE_SCHEME)
  ) {
    return undefined;
  }
  const csp = readMcpAppCsp(value.csp);
  const permissions = readMcpAppPermissions(value.permissions);
  return {
    attachmentId,
    server,
    tool,
    resourceUri,
    ...(csp === undefined ? {} : { csp }),
    ...(permissions === undefined ? {} : { permissions }),
    ...(typeof value.prefersBorder === "boolean" ? { prefersBorder: value.prefersBorder } : {}),
  };
}

export function mcpAppReferencesEqual(left: McpAppReference, right: McpAppReference): boolean {
  return (
    left.attachmentId === right.attachmentId &&
    left.server === right.server &&
    left.tool === right.tool &&
    left.resourceUri === right.resourceUri
  );
}

/** Block undeclared origins, including self, which would expose GOAT's API. */
export function mcpAppContentSecurityPolicy(csp: McpAppCsp | undefined): string {
  const resources = csp?.resourceDomains?.join(" ") ?? "";
  const list = (domains: ReadonlyArray<string> | undefined, fallback: string) =>
    domains === undefined || domains.length === 0 ? fallback : domains.join(" ");
  const offline = (csp?.connectDomains?.length ?? 0) === 0;
  return [
    "default-src 'none'",
    `script-src 'unsafe-inline' ${resources}`.trim(),
    `style-src 'unsafe-inline' ${resources}`.trim(),
    `img-src data: blob: ${resources}`.trim(),
    `font-src data: ${resources}`.trim(),
    `media-src data: blob: ${resources}`.trim(),
    `connect-src ${list(csp?.connectDomains, "'none'")}`,
    `frame-src ${list(csp?.frameDomains, "'none'")}`,
    "object-src 'none'",
    `base-uri ${list(csp?.baseUriDomains, "'none'")}`,
    "form-action 'none'",
    ...(offline ? ["webrtc 'block'"] : []),
  ].join("; ");
}

const escapeCspAttribute = (value: string) =>
  value.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

/** The route's sandbox header keeps origins opaque; the document CSP can only tighten it. */
export function injectMcpAppCsp(html: string, csp: McpAppCsp | undefined): string {
  const meta = `<meta http-equiv="Content-Security-Policy" content="${escapeCspAttribute(
    mcpAppContentSecurityPolicy(csp),
  )}">`;
  // Insert after the doctype to preserve standards mode; the parser moves it into the head.
  const doctype = /^\uFEFF?\s*<!doctype[^>]*>/i.exec(html);
  return doctype
    ? `${doctype[0]}${meta}${html.slice(doctype[0].length)}`
    : `<!doctype html>${meta}${html}`;
}

export function mcpAppAllowAttribute(permissions: McpAppPermissions | undefined): string {
  const granted = new Set<string>();
  if (permissions?.camera) granted.add("camera");
  if (permissions?.microphone) granted.add("microphone");
  if (permissions?.geolocation) granted.add("geolocation");
  if (permissions?.clipboardWrite) granted.add("clipboard-write");
  return ARTIFACT_IFRAME_PERMISSIONS_POLICY.split("; ")
    .map((entry) => {
      const feature = entry.split(" ", 1)[0] ?? "";
      return granted.has(feature) ? feature : entry;
    })
    .join("; ");
}

export function clampMcpAppHeight(height: number): number {
  if (!Number.isFinite(height)) return MCP_APP_DEFAULT_HEIGHT;
  return Math.round(Math.min(MCP_APP_MAX_HEIGHT, Math.max(MCP_APP_MIN_HEIGHT, height)));
}

export function mcpAppFileName(reference: McpAppReference): string {
  const name = reference.tool.replace(/[^\w.-]+/g, "-").slice(0, 80) || "app";
  return `${name}.html`;
}
