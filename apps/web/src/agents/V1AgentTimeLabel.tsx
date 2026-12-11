import { tickTextContent } from "~/lib/tickTextContent";
import { formatDuration } from "./agentDuration";

export function V1AgentTimeLabel({ startedAt, endedAt = null, live }: {
  readonly startedAt: number | null;
  readonly endedAt?: number | null;
  readonly live: boolean;
}) {
  if (startedAt === null || !Number.isFinite(startedAt)) return null;
  return (
    <span className="tabular-nums" ref={tickTextContent(
      now => formatDuration(Math.max(0, (endedAt ?? now) - startedAt)),
      live && endedAt === null,
    )} />
  );
}
