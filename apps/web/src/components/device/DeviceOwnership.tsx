import type { DeviceServiceState, DeviceSummary, EnvironmentId, ThreadId } from "@goat2/contracts";
import { Link } from "~/npm-shims/tanstack-react-router.tsx";

import { useQuietThreadShell } from "~/state/entities";
import { useWebT } from "~/device/webI18n";

const matches = (
  entry: { readonly hostId: string; readonly deviceId: string; readonly deviceName?: string },
  device: Pick<DeviceSummary, "hostId" | "id" | "name">,
) =>
  entry.hostId === device.hostId &&
  (entry.deviceId === device.id || entry.deviceName === device.name);

/** Who started a running device and which other threads have it open, so leftovers have an owner. */
export function DeviceOwnership(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly state: Pick<DeviceServiceState, "bootedBy" | "sessions">;
  readonly device: Pick<DeviceSummary, "hostId" | "id" | "name" | "booted">;
}) {
  const t = useWebT();
  if (!props.device.booted) return null;
  const starter = props.state.bootedBy?.find((entry) => matches(entry, props.device));
  const holders = [
    ...new Set(
      props.state.sessions
        .filter((session) => matches(session, props.device) && session.threadId !== props.threadId)
        .map((session) => session.threadId),
    ),
  ].filter((threadId) => threadId !== starter?.threadId);
  if (starter === undefined && holders.length === 0) return null;
  return (
    <span className="truncate text-xs text-muted-foreground">
      {starter === undefined ? null : starter.threadId === props.threadId ? (
        t("deviceUi.startedThisThread")
      ) : (
        <>
          {t("deviceUi.startedBy")} <ThreadName environmentId={props.environmentId} threadId={starter.threadId} />
        </>
      )}
      {holders.map((threadId, index) => (
        <span key={threadId}>
          {index === 0 ? <>{starter === undefined ? "" : " · "}{t("deviceUi.openIn")} </> : ", "}
          <ThreadName environmentId={props.environmentId} threadId={threadId} />
        </span>
      ))}
    </span>
  );
}

function ThreadName(props: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId }) {
  const t = useWebT();
  const shell = useQuietThreadShell(props);
  const finished =
    shell !== null && (shell.settledOverride === "settled" || shell.archivedAt !== null);
  return (
    <>
      <Link
        to="/$environmentId/$threadId"
        params={{ environmentId: props.environmentId, threadId: props.threadId }}
        className="underline underline-offset-2"
      >
        {shell?.title?.trim() || t("deviceUi.anotherThread")}
      </Link>
      {finished ? ` (${t("deviceUi.finished")})` : ""}
    </>
  );
}
