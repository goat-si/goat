// Live status for a Connectors Hub card whose spec is a sidecar slot. The slot is not a messenger connection.
import { useWebT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { text } from "../../providers/ui.tsx";
import { useBotChannelsHost, type BotChannelHostPort } from "../botChannelHostAdapter.ts";
import { SidecarSlotSummaryRow } from "../SidecarSlotSummaryRow.tsx";

export function ConnectorSidecarStatus({
  slotId,
  port,
}: {
  readonly slotId: string;
  readonly port?: BotChannelHostPort | null;
}) {
  const t = useWebT();
  const channels = useBotChannelsHost(port);
  const sidecars = channels.sidecars;
  const slot = sidecars.kind === "ready" ? sidecars.slots.find((item) => item.settings.slotId === slotId) : undefined;
  return (
    <div data-connector-sidecar={slotId} style={{ minWidth: 0 }}>
      {slot ? <SidecarSlotSummaryRow slot={slot} /> : null}
      {sidecars.kind === "error" ? (
        <p role="alert" data-connector-sidecar-error style={{ ...text(12, "var(--signal-danger)"), margin: 0 }}><HostErrorText message={sidecars.message} /></p>
      ) : null}
      {sidecars.kind === "ready" && slot === undefined ? (
        <p data-connector-sidecar-missing style={{ ...text(12, "var(--fg-secondary)"), margin: 0 }}>{t("settings.channels.sidecars.connectorMissing")}</p>
      ) : null}
    </div>
  );
}
