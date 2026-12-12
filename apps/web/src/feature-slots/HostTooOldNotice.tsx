// What a slot shows in place of a feature the connected host cannot run (FeatureSlotHost.tsx): the host lacks a capability
// the feature's manifest requires, or its contracts version is below the manifest's contractsMin.
import { useWebT } from "../i18n/index.ts";

export function HostTooOldNotice({ featureId, missingCapabilities }: { readonly featureId: string; readonly missingCapabilities: readonly string[] }) {
  const t = useWebT();
  return (
    <div
      role="status"
      data-feature-host-too-old={featureId}
      data-missing-capabilities={missingCapabilities.join(" ")}
      style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 6, padding: 24, textAlign: "center", fontSize: 13 }}
    >
      <p style={{ margin: 0, color: "var(--fg-primary)", fontWeight: 600 }}>{t("featureSlots.hostTooOld.title")}</p>
      <p style={{ margin: 0, color: "var(--fg-muted)" }}>{t("featureSlots.hostTooOld.body")}</p>
    </div>
  );
}
