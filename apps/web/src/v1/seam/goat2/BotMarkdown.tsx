// GOAT 2 seam (lane F, gap G8 / goat2_chat_media_parity S1): a bot's answer in its chat bubble or
// worker panel, drawn by v1's ChatMarkdown as v1's thread timeline draws an assistant message
// (components/chat/TimelineAssistantRows.tsx:95-112 @916b5ccc1b2). When threadId/cwd are supplied
// (e.g. WorkerPanel), workspace and thread-owned media assets resolve through the host and open in
// ExpandedImageDialog.
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { shouldPreserveAssistantLineBreaks } from "@goat/shared/markdownPipeline";
import ChatMarkdown from "../../components/ChatMarkdown";
import { MESSAGE_HEADING_LEVEL } from "../../components/chat/TimelineRowParts";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { TimelineThreadContext, TimelineWorkspaceContext } from "./timeline/threadContext.ts";

export function V1BotMarkdown(props: {
  readonly text: string;
  readonly streaming?: boolean;
  readonly streamingId?: string;
  readonly threadId?: string | null | undefined;
  readonly cwd?: string | null | undefined;
}) {
  const threadId = props.threadId?.trim() || null;
  const cwd = props.cwd?.trim() || undefined;
  const threadRef = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : undefined;
  const markdown = (
    <V1Boundary data-bot-markdown="" style={{ background: "transparent", minWidth: 0, width: "100%" }}>
      <ChatMarkdown
        text={props.text}
        renderInsights
        cwd={cwd}
        threadRef={threadRef}
        environmentId={GOAT2_ENVIRONMENT_ID}
        isStreaming={props.streaming === true}
        streamingId={props.streamingId}
        lineBreaks={shouldPreserveAssistantLineBreaks(props.text)}
        headingLevelOffset={MESSAGE_HEADING_LEVEL}
      />
    </V1Boundary>
  );
  if (!threadId && !cwd) return markdown;
  return (
    <TimelineThreadContext.Provider value={threadId}>
      <TimelineWorkspaceContext.Provider value={cwd ?? null}>
        {markdown}
      </TimelineWorkspaceContext.Provider>
    </TimelineThreadContext.Provider>
  );
}
