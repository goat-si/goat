import { isWorkspaceImagePreviewPath } from "@goat2/shared/mediaPreview";
import { COMPUTER_USE_TOOL_SOURCE, dynamicToolSurface } from "@goat2/shared/toolActivity";
import type { ToolActivityIcon, ToolActivitySource, ToolActivitySurface } from "@goat2/contracts";
import {
  activityIcon,
  activitySource,
  trimmedString,
  type ExtractedToolActivityPresentation,
  type ToolActivityIcon as ClientIcon,
  type ToolActivitySource as ClientSource,
  type ToolActivitySurface as ClientSurface,
} from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A): the icon and source parsers and the tool summary; v1 callers keep this path.
export {
  workEntryToolSummary,
  type ExtractedToolActivityPresentation,
} from "@goat2/client/work-log";

// Fail typecheck when v1's contract types and the client's structural copies drift apart.
type Assert<T extends true> = T;
type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;
export type ToolActivityIconMatchesClient = Assert<Same<ClientIcon, ToolActivityIcon>>;
export type ToolActivitySourceMatchesClient = Assert<Same<ClientSource, ToolActivitySource>>;
export type ToolActivitySurfaceMatchesClient = Assert<Same<ClientSurface, ToolActivitySurface>>;

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

export function extractToolActivityPresentation(
  payloadValue: unknown,
): ExtractedToolActivityPresentation {
  const payload = asRecord(payloadValue);
  const retainedSource = activitySource(payload?.toolSource);
  const toolSurface =
    payload?.toolSurface === "browser" || payload?.toolSurface === "computer"
      ? payload.toolSurface
      : retainedSource?.kind === "computer" || retainedSource?.kind === "browser"
        ? retainedSource.kind
        : payload?.type === "dynamic_tool"
          ? dynamicToolSurface(
              typeof payload.toolName === "string" ? payload.toolName : undefined,
              payload.input,
            )
          : undefined;
  const toolSource =
    toolSurface === "computer" && retainedSource?.kind !== "computer"
      ? COMPUTER_USE_TOOL_SOURCE
      : retainedSource;
  const toolIcon = activityIcon(payload?.toolIcon);
  const viewedImagePath = trimmedString(payload?.viewedImagePath, 4096);
  return {
    ...(toolSurface ? { toolSurface } : {}),
    ...(toolIcon ? { toolIcon } : {}),
    ...(toolSource ? { toolSource } : {}),
    ...(viewedImagePath &&
    !/[\r\n]/.test(viewedImagePath) &&
    isWorkspaceImagePreviewPath(viewedImagePath)
      ? { viewedImagePath }
      : {}),
  };
}

