// GOAT 2 seam (lane F, gap G8): a bot's answer in its chat bubble, drawn by v1's ChatMarkdown exactly as v1's thread
// timeline draws an assistant message (components/chat/TimelineAssistantRows.tsx:95-112 @916b5ccc1b2): line breaks kept
// when shouldPreserveAssistantLineBreaks says so, headings offset by MESSAGE_HEADING_LEVEL, a streaming answer keyed by
// its item id so text already shown does not fade in again. A bot chat has no workspace, so there is no cwd for file links.
import { shouldPreserveAssistantLineBreaks } from "@goat/shared/markdownPipeline";
import ChatMarkdown from "../../components/ChatMarkdown";
import { MESSAGE_HEADING_LEVEL } from "../../components/chat/TimelineRowParts";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "./environment";

export function V1BotMarkdown(props: { readonly text: string; readonly streaming?: boolean; readonly streamingId?: string }) {
  return (
    <V1Boundary data-bot-markdown="" style={{ background: "transparent" }}>
      <ChatMarkdown
        text={props.text}
        renderInsights
        cwd={undefined}
        environmentId={GOAT2_ENVIRONMENT_ID}
        isStreaming={props.streaming === true}
        streamingId={props.streamingId}
        lineBreaks={shouldPreserveAssistantLineBreaks(props.text)}
        headingLevelOffset={MESSAGE_HEADING_LEVEL}
      />
    </V1Boundary>
  );
}
