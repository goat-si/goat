import type { CommandOutputView } from "../../timeline/commandOutput";
import type { EnvironmentId, ThreadId, TurnItemId } from "@goat2/contracts";
import { TERMINAL_PALETTES, terminalOutputSpans } from "@goat2/shared/terminalOutput";
import { useLayoutEffect, useRef } from "react";

import { useWebT } from "../../i18n/index";
import { capToolOutput } from "./toolOutputDisplayCap";
import { useTheme } from "../../hooks/useTheme";
import { useServerConfig } from "../../state/entities";
import { orchestrationEnvironment } from "../../state/orchestration";
import { useEnvironmentQuery } from "../../state/query";
import { CopyRegion } from "./ToolCallCard";
import { useInitialOutputReady, type TurnItemSource } from "./timelineRowContext";
import { OutputLoadError } from "./OutputLoadError";
import "../../i18n/groups/threadView.ts";

const FOLLOW_SLACK_PX = 8;

export function useCommandOutputStreaming(environmentId: EnvironmentId): boolean {
  return (
    useServerConfig(environmentId, { trackForgeLinking: false })?.environment.capabilities
      .commandOutputStreaming === true
  );
}

/**
 * Output of one expanded command row: streams while the command runs, then
 * shows its final output. Mount it only when `useCommandOutputStreaming` holds
 * or a `source` serves the output.
 * It subscribes only while mounted, so collapsed rows and other threads receive nothing.
 */
export function CommandOutputPanel(props: {
  readonly onInitialOutputReady?: (() => void) | undefined;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly source?: TurnItemSource["commandOutput"] | undefined;
}) {
  const input = { threadId: props.threadId, itemId: props.itemId };
  const { data, error } = useEnvironmentQuery<CommandOutputView, unknown>(
    props.source
      ? props.source(input)
      : orchestrationEnvironment.v2.commandOutput({ environmentId: props.environmentId, input }),
  );
  useInitialOutputReady(data === null && !error, props.onInitialOutputReady);
  const scrollRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const text = data?.output.text ?? "";
  const { resolvedTheme } = useTheme();
  const t = useWebT();

  useLayoutEffect(() => {
    if (text.length === 0) return;
    const element = scrollRef.current;
    if (element && followRef.current) element.scrollTop = element.scrollHeight;
  }, [text]);

  if (text.length === 0) {
    if (error) return <OutputLoadError error={error} />;
    if (data === null) return <div className="text-muted-foreground italic">{t("threadView.loadingOutput")}</div>;
    return data.running ? null : <div className="text-muted-foreground italic">{t("chat.noOutput")}</div>;
  }
  // Parse after all hooks to preserve the text/theme compiler cache.
  const display = capToolOutput(text);
  const spans = terminalOutputSpans(display.text, TERMINAL_PALETTES[resolvedTheme]);
  return (
    <CopyRegion text={text} label={t("threadView.copyOutput")}>
      {display.truncated ? <div className="pe-7 text-muted-foreground italic">{t("chat.outputDisplayTruncated", { size: display.totalBytes })}</div> : null}
      <div
        ref={scrollRef}
        onScroll={(event) => {
          const element = event.currentTarget;
          followRef.current =
            element.scrollHeight - element.scrollTop - element.clientHeight <= FOLLOW_SLACK_PX;
        }}
        className="scroll-edge-fade max-h-48 overflow-auto pe-7 text-foreground/80"
      >
        {data?.output.truncated ? (
          <div className="text-muted-foreground italic">{t("threadView.earlierOutput")}</div>
        ) : null}
        {spans.map((span, index) =>
          span.style === null ? (
            span.text
          ) : (
            // Spans never reorder and are rebuilt on each update.
            // oxlint-disable-next-line react/no-array-index-key
            <span key={index} style={span.style}>
              {span.text}
            </span>
          ),
        )}
      </div>
    </CopyRegion>
  );
}
