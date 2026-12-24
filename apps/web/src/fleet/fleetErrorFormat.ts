// Presentation-layer Fleet error formatter: maps known host client messages, Fleet HTTP/runtime/MCP
// error patterns, and raw snake_case wire slugs to localized copy across all 9 web locales.
import { webT, type WebLocale } from "../i18n/index.ts";
import { localizeFixedMessage } from "../settings/fixedMessages.ts";

const RUNTIME_STATUS_RE = /^runtime status failed \((\d+)\)$/i;
const ROUTING_UPDATE_RE = /^routing update failed \((\d+)\)$/i;
const REMOTE_MCP_HTTP_RE =
  /^(?:remote mcp (?:status|settings)|client token creation|revoke(?:-all)?) failed \((\d+)\)$/i;
const MALFORMED_PAYLOAD_RE =
  /^malformed (?:runtime status|routing settings|remote mcp (?:status|settings)|client token) (?:payload|response)$/i;
const SNAKE_SLUG_RE = /^[a-z0-9]+(?:_[a-z0-9]+)+$/;

export function formatFleetErrorMessage(raw: string, locale?: WebLocale): string {
  const trimmed = raw.trim();
  if (!trimmed) return webT("fleet.analysis.requestFailed", undefined, locale);

  const hostLocalized = localizeFixedMessage(trimmed, locale);
  if (hostLocalized !== trimmed) return hostLocalized;

  if (trimmed === "Host HTTP transport unavailable") {
    return webT("fleet.error.hostHttpUnavailable", undefined, locale);
  }
  if (trimmed === "Local host is not connected.") {
    return webT("fleet.error.localHostDisconnected", undefined, locale);
  }
  const runtimeMatch = RUNTIME_STATUS_RE.exec(trimmed);
  if (runtimeMatch?.[1]) {
    return webT("fleet.error.runtimeStatusFailed", { status: runtimeMatch[1] }, locale);
  }
  const routingMatch = ROUTING_UPDATE_RE.exec(trimmed);
  if (routingMatch?.[1]) {
    return webT("fleet.error.routingUpdateFailed", { status: routingMatch[1] }, locale);
  }
  const mcpMatch = REMOTE_MCP_HTTP_RE.exec(trimmed);
  if (mcpMatch?.[1]) {
    return webT("fleet.error.remoteMcpFailed", { status: mcpMatch[1] }, locale);
  }
  if (MALFORMED_PAYLOAD_RE.test(trimmed)) {
    return webT("fleet.error.invalidResponse", undefined, locale);
  }
  if (SNAKE_SLUG_RE.test(trimmed)) {
    const words = trimmed.replaceAll("_", " ");
    return words.charAt(0).toUpperCase() + words.slice(1);
  }
  return trimmed;
}
