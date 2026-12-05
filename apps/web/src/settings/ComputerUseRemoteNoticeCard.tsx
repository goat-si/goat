// Calm local-only notice card rendered on Settings > Computer use when a remote machine is selected.
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";

export function ComputerUseRemoteNoticeCard({ targetLabel }: { readonly targetLabel: string }) {
  const t = useWebT();
  return (
    <section
      aria-label={t("settings.computerUse.remote.aria")}
      data-cua-remote-only=""
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 12,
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
