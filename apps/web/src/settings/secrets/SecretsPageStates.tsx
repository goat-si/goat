import { INK, MUTED, text } from "../../providers/ui.tsx";
import { CARD_STYLE, SECONDARY_BUTTON } from "../projects/styles.tsx";
import type { SecretsCopy } from "./copy.ts";
import type { SecretEntry } from "./types.ts";

export type LoadState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly secrets: readonly SecretEntry[] }
  | { readonly kind: "disconnected"; readonly message?: string }
  | { readonly kind: "unavailable"; readonly message?: string }
  | { readonly kind: "error"; readonly message?: string };

export function SecretsLoadingSkeleton({ label }: { readonly label: string }) {
  return (
    <div role="status" aria-live="polite" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <span style={text(12, MUTED)}>{label}</span>
      {[0, 1, 2].map((index) => (
        <div
          key={index}
          aria-hidden="true"
          style={{
            ...CARD_STYLE,
            gap: 10,
            opacity: 0.65,
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", gap: 12 }}>
            <div
              style={{
                width: "34%",
                height: 16,
                borderRadius: "var(--radius-mark)",
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
            <div
              style={{
                width: 140,
                height: 22,
                borderRadius: "var(--radius-mark)",
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
          </div>
          <div
            style={{
              width: "58%",
              height: 12,
              borderRadius: "var(--radius-mark)",
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            }}
          />
        </div>
      ))}
    </div>
  );
}

export function SecretsLoadFailure({ state, copy, onRetry }: {
  readonly state: Exclude<LoadState, { readonly kind: "loading" | "ready" }>;
  readonly copy: SecretsCopy;
  readonly onRetry: () => void;
}) {
  return (
    <section
      role="alert"
      style={{
        ...CARD_STYLE,
        ...(state.kind === "error" ? { border: "1px solid var(--goat2-danger-border, #F2C9C9)" } : {}),
      }}
    >
      <div style={text(14, INK, 600)}>
        {state.kind === "disconnected"
          ? copy.disconnectedTitle
          : state.kind === "unavailable"
            ? copy.unavailableTitle
            : copy.errorTitle}
      </div>
      <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
        {state.message ??
          (state.kind === "disconnected"
            ? copy.disconnectedBody
            : state.kind === "unavailable"
              ? copy.unavailableBody
              : copy.errorBody)}
      </p>
      <div>
        <button
          type="button"
          data-secret-btn="secondary"
          onClick={onRetry}
          style={SECONDARY_BUTTON}
        >
          {copy.retryButton}
        </button>
      </div>
    </section>
  );
}
