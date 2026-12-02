import type { MemoryStatusSnapshot } from "../../host/memory.ts";
import { useWebT } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { deriveStorageMeters, type MemoryStorageBarItem } from "./memoryViewModel.ts";

export interface MemoryStorageMeterProps {
  readonly status: MemoryStatusSnapshot;
  readonly compacting?: boolean | undefined;
  readonly disconnected?: boolean | undefined;
  readonly compactMessage?: string | null | undefined;
  readonly onCompact?: (() => void) | undefined;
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

export function MemoryStorageMeter({
  status,
  compacting = false,
  disconnected = false,
  compactMessage = null,
  onCompact,
}: MemoryStorageMeterProps) {
  const webT = useWebT();
  const { bars, isBudgetFull, fullBannerText } = deriveStorageMeters(status);
  const titleText = webT("settings.memory.config.storageTitle");
  const compactDisabled = compacting || disconnected;

  return (
    <section
      aria-label={titleText}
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
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0, textWrap: "balance" }}>{titleText}</h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>
            {webT("settings.memory.config.storageSubtitle")}
          </p>
        </div>

        {onCompact ? (
          <button
            type="button"
            data-memory-compact-button=""
            disabled={compactDisabled}
            onClick={onCompact}
            style={{
              all: "unset",
              boxSizing: "border-box",
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              height: 28,
              paddingInline: 12,
              borderRadius: 8,
              cursor: compactDisabled ? "default" : "pointer",
              opacity: compactDisabled ? 0.5 : 1,
              flexShrink: 0,
              color: INK,
              boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
              ...text(13, INK, 500),
              whiteSpace: "nowrap",
            }}
          >
            {compacting
              ? webT("settings.memory.config.compacting")
              : webT("settings.memory.config.compact")}
          </button>
        ) : null}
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
                  style={{
                    ...text(
                      12,
                      bar.tone === "full"
                        ? "var(--goat2-danger, #D83A3A)"
                        : bar.tone === "warn"
                          ? "var(--goat2-status-warn, #C27A0E)"
                          : MUTED,
                    ),
                    fontVariantNumeric: "tabular-nums",
                  }}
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

      {compactMessage ? (
        <div
          role="status"
          data-memory-compact-notice=""
          style={{
            ...text(12, "var(--goat2-status-ready, #1F9D55)", 500),
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {compactMessage}
        </div>
      ) : null}
    </section>
  );
}
