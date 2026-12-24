// Calm local-only notice card rendered on Settings > Computer use when a remote machine is selected.
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { CARD_SURFACE } from "../components/ui/cardSurface.ts";

export function ComputerUseRemoteNoticeCard({ targetLabel }: { readonly targetLabel: string }) {
  const t = useWebT();
  return (
    <section
      aria-label={t("settings.computerUse.remote.aria")}
      data-cua-remote-only=""
      style={{
        ...CARD_SURFACE,
        padding: "16px 18px",
        display: "flex",
        flexDirection: "column",
        gap: 6,
      }}
    >
      <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{t("settings.computerUse.remote.title")}</h2>
      <p style={{ ...text(12, MUTED), margin: 0 }}>
        {t("settings.computerUse.remote.body", { target: targetLabel })}
      </p>
    </section>
  );
}
