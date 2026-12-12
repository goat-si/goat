// The MCP app frame's feature module (P15-10): renders a timeline row of kind "mcp-app" (timeline.itemRenderer slot).
import type { TimelineItemSlotProps, WebFeatureModule } from "../../feature-sdk/slots.ts";
import { McpAppFrame } from "./McpAppFrame.tsx";

function McpAppTimelineItem({ row, environmentId, conversationThreadId, awaitingUser, onSendAppMessage, onFullscreenChange }: TimelineItemSlotProps) {
  // The registration's condition (item=mcp-app) routes only these rows here.
  if (row.kind !== "mcp-app") throw new Error("the mcp-app timeline renderer got a " + row.kind + " row");
  return (
    <McpAppFrame
      key={row.mcpApp.attachmentId}
      environmentId={environmentId}
      threadId={row.sourceThreadId}
      conversationThreadId={conversationThreadId ?? row.sourceThreadId}
      itemId={row.itemId}
      revision={row.revision}
      app={row.mcpApp}
      onSendMessage={onSendAppMessage}
      awaitingUser={awaitingUser}
      onFullscreenChange={onFullscreenChange}
    />
  );
}

const feature: WebFeatureModule = { slots: { "timeline.itemRenderer": McpAppTimelineItem } };

export default feature;
