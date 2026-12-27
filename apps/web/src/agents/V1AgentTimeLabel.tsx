import { tickTextContent } from "~/lib/tickTextContent";
import { localizeDurationText } from "../durationText.ts";
import { useWebLocale } from "../i18n/index.ts";
import { formatDuration } from "@goat2/client/orchestration-timing";

export function V1AgentTimeLabel({ startedAt, endedAt = null, live }: {
  readonly startedAt: number | null;
  readonly endedAt?: number | null;
  readonly live: boolean;
}) {
  const locale = useWebLocale();
  if (startedAt === null || !Number.isFinite(startedAt)) return null;
  return (
    <span className="tabular-nums" ref={tickTextContent(
      now => localizeDurationText(formatDuration(Math.max(0, (endedAt ?? now) - startedAt)), locale),
      live && endedAt === null,
    )} />
  );
}
