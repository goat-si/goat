import type { MemoryStatusSnapshot } from "../../host/memory.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { deriveStorageMeters, type MemoryStorageBarItem } from "./memoryViewModel.ts";

export interface MemoryStorageMeterProps {
  readonly status: MemoryStatusSnapshot;
}

function barFillColor(tone: MemoryStorageBarItem["tone"]): string {
  switch (tone) {
    case "full":
      return "var(--goat2-danger, #D83A3A)";
    case "warn":
      return "var(--goat2-status-warn, #C27A0E)";
    default:
      return "var(--goat2-ink, #0D0D0D)";
  }
}

export function MemoryStorageMeter({ status }: MemoryStorageMeterProps) {
  const { bars, isBudgetFull, fullBannerText } = deriveStorageMeters(status);

  return (
    <section
      aria-label="Storage"
      data-memory-storage-card=""
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 12,
        padding: "16px 18px",
        display: "flex",
        flexDirection: "column",
        gap: 12,
      }}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        <h2 style={{ ...text(15, INK, 600), margin: 0 }}>Storage</h2>
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          Space used by saved memory files, change history, search index, and pending sync updates.
        </p>
      </div>

      {isBudgetFull && fullBannerText ? (
        <div
          role="alert"
          data-memory-full-banner=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            border: "1px solid var(--goat2-danger, #D83A3A)",
            borderRadius: 8,
            padding: "10px 12px",
            ...text(12, "var(--goat2-danger, #D83A3A)", 500),
          }}
        >
          {fullBannerText}
        </div>
      ) : null}

      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {bars.map((bar) => {
          const fill = barFillColor(bar.tone);
          const clampedPercent = Math.max(0, Math.min(100, bar.percent));
          return (
            <div
              key={bar.id}
              data-memory-storage-bar={bar.id}
              data-memory-storage-tone={bar.tone}
              style={{ display: "flex", flexDirection: "column", gap: 5 }}
            >
              <div
                style={{
                  display: "flex",
                  alignItems: "baseline",
                  justifyContent: "space-between",
                  gap: 10,
                  flexWrap: "wrap",
                }}
              >
                <span style={text(13, INK, 500)}>{bar.label}</span>
                <span
                  style={text(
                    12,
                    bar.tone === "full"
                      ? "var(--goat2-danger, #D83A3A)"
                      : bar.tone === "warn"
                        ? "var(--goat2-status-warn, #C27A0E)"
                        : MUTED,
                  )}
                >
                  {bar.detail}
                </span>
              </div>

              <div
                role="progressbar"
                aria-label={bar.label}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={clampedPercent}
                style={{
                  width: "100%",
                  height: 7,
                  borderRadius: 999,
                  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                  overflow: "hidden",
                }}
              >
                <div
                  style={{
                    width: `${clampedPercent}%`,
                    height: "100%",
                    borderRadius: 999,
                    backgroundColor: fill,
                    transition: "width 160ms ease",
                  }}
                />
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}
