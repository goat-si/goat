// Calm local-only notice card rendered on Settings > Computer use when a remote machine is selected.
import { INK, MUTED, text } from "../providers/ui.tsx";

export function ComputerUseRemoteNoticeCard({ targetLabel }: { readonly targetLabel: string }) {
  return (
    <section
      aria-label="Local permissions and apps"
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
      <h2 style={{ ...text(15, INK, 600), margin: 0 }}>Permissions and Allowed Apps</h2>
      <p style={{ ...text(12, MUTED), margin: 0 }}>
        {`Helper diagnostics, OS permissions, and per-thread Allowed Apps are managed directly on ${targetLabel}. Enable Computer Use and Agent cursor settings above apply to ${targetLabel}.`}
      </p>
    </section>
  );
}
