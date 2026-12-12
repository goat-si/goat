// The artifact a bot's own artifact.create / artifact.update / artifact.promote call wrote, so its chat can show the
// chip the thread view puts under a turn (apps/mobile TurnArtifactChip, apps/web turnArtifactTargets.ts). The host
// keeps the artifact's ids, version, kind and title on the tool row (CompactArtifactRef); a live row carries the
// whole result, and an update logged before that still names its artifact by its arguments.
import type { OrchestrationV2TurnItem } from "@goat2/contracts";
import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";
import { resolveGoatMcpShippedToolId } from "@goat2/shared/goatMcpToolPresentation";

/** An artifact the bot wrote, as its chip opens it. */
export interface GoatBotArtifactReference {
  readonly artifactId: string;
  readonly title: string | null;
  /** The version the call wrote; null opens the newest. */
  readonly version: number | null;
}

const PATHS = new Set(["artifact.create", "artifact.update", "artifact.promote"]);
// The host's tool names as providers spell them: goat_artifact_create, mcp__goat__goat_artifact_create, ...
const TOOL_NAME = /(?:^|[._:-]|__)goat_artifact_(create|update|promote)$/;
const ARTIFACT_ID = /^art_[A-Za-z0-9]{1,64}$/;

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const idOf = (value: unknown) =>
  typeof value === "string" && ARTIFACT_ID.test(value) ? value : null;
const textOf = (value: unknown) =>
  typeof value === "string" && value.trim().length > 0 ? value : null;
const versionOf = (value: unknown) =>
  typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;

// A result arrives as the value, an MCP envelope, GOAT's {status, value}, or JSON text inside one.
function resultValue(output: unknown, depth = 0): unknown {
  if (depth > 4) return null;
  if (typeof output === "string") {
    try {
      return resultValue(JSON.parse(output), depth + 1);
    } catch {
      return null;
    }
  }
  if (!isRecord(output) || output.isError === true) return null;
  if (isRecord(output.structuredContent)) return resultValue(output.structuredContent, depth + 1);
  if (output.status === "ok" && "value" in output) return resultValue(output.value, depth + 1);
  if (Array.isArray(output.content)) {
    const first: unknown = output.content[0];
    return isRecord(first) ? resultValue(first.text, depth + 1) : null;
  }
  return output;
}

function artifactCall(
  item: Extract<OrchestrationV2TurnItem, { readonly type: "dynamic_tool" }>,
): { readonly kind: string; readonly args: Readonly<Record<string, unknown>> } | null {
  if (typeof item.toolName !== "string") return null;
  if (resolveGoatMcpShippedToolId(item.toolName) === "goat_call") {
    const target = goatCallTarget(item.input);
    if (typeof target.path !== "string" || !PATHS.has(target.path)) return null;
    return {
      kind: target.path.slice("artifact.".length),
      args: isRecord(target.args) ? target.args : {},
    };
  }
  const kind = TOOL_NAME.exec(item.toolName)?.[1];
  return kind === undefined ? null : { kind, args: isRecord(item.input) ? item.input : {} };
}

/**
 * The artifact a finished artifact write names, or null for another tool, a failed or unfinished
 * call, or a create whose row does not name its artifact.
 */
export function goatBotArtifactOfItem(
  item: OrchestrationV2TurnItem,
): GoatBotArtifactReference | null {
  if (item.type !== "dynamic_tool" || item.status !== "completed") return null;
  const call = artifactCall(item);
  if (call === null) return null;
  const output: unknown = item.output;
  if (isRecord(output) && output.isError === true) return null;
  const result = resultValue(output);
  if (isRecord(result) && isRecord(result.artifact)) {
    const artifact = result.artifact;
    const artifactId = idOf(artifact.artifactId);
    if (artifactId !== null) {
      return {
        artifactId,
        title: textOf(artifact.title) ?? textOf(call.args.title),
        version:
          (isRecord(result.version) ? versionOf(result.version.version) : null) ??
          versionOf(artifact.version) ??
          versionOf(artifact.latestVersion),
      };
    }
  }
  const updated = call.kind === "update" ? idOf(call.args.artifactId) : null;
  if (updated === null) return null;
  const expected = versionOf(call.args.expectedVersion);
  return {
    artifactId: updated,
    title: textOf(call.args.title),
    version: expected === null ? null : expected + 1,
  };
}
