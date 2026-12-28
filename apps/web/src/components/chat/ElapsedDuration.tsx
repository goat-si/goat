import { formatDuration } from "@goat2/client/orchestration-timing";
import { tickTextContent } from "~/lib/tickTextContent";
import { localizeDurationText } from "../../durationText.ts";
import { useWebLocale } from "../../i18n/index.ts";

export function ElapsedDuration({
  startedAt,
  endedAt,
  live,
  className,
}: {
  startedAt: string | null;
  endedAt: string | null;
  live: boolean;
  className: string;
}) {
  const locale = useWebLocale();
  if (!startedAt) return null;
  const start = Date.parse(startedAt);
  const end = endedAt ? Date.parse(endedAt) : null;
  if (!Number.isFinite(start) || (end !== null && !Number.isFinite(end))) return null;
  return (
    <span
      className={className}
      ref={tickTextContent(
        (nowMs) => localizeDurationText(formatDuration(Math.max(0, (end ?? nowMs) - start)), locale),
        live && end === null,
      )}
    />
  );
}
