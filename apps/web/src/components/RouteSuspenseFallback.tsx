// Calm, theme-token-matching loading fallback for lazy-loaded routes and panels.
// Uses --goat2-canvas, --goat2-surface-muted, and --goat2-border to avoid jarring spinners or layout jumps.
export function RouteSuspenseFallback({
  variant = "page",
  label = "Loading…",
}: {
  readonly variant?: "page" | "panel" | "drawer" | "dialog";
  readonly label?: string;
}) {
  if (variant === "drawer") {
    return (
      <div
        role="status"
        aria-label={label}
        data-route-suspense-fallback="drawer"
        style={{
          backgroundColor: "var(--goat2-canvas, #FFFFFF)",
          borderTop: "1px solid var(--goat2-border, #ECECEC)",
          flexShrink: 0,
          height: 180,
          padding: 12,
          width: "100%",
        }}
      >
        <div
          style={{
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: 6,
            height: 12,
            maxWidth: 160,
            width: "40%",
          }}
        />
      </div>
    );
  }

  if (variant === "panel") {
    return (
      <div
        role="status"
        aria-label={label}
        data-route-suspense-fallback="panel"
        style={{
          backgroundColor: "var(--goat2-canvas, #FFFFFF)",
          borderLeft: "1px solid var(--goat2-border, #ECECEC)",
          display: "flex",
          flexDirection: "column",
          gap: 12,
          height: "100%",
          minHeight: 0,
          padding: 16,
          width: 360,
        }}
      >
        <div
          style={{
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: 6,
            height: 24,
            width: "55%",
          }}
        />
        <div
          style={{
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            borderRadius: 8,
            flex: 1,
            minHeight: 0,
            opacity: 0.7,
            width: "100%",
          }}
        />
      </div>
    );
  }

  if (variant === "dialog") {
    return (
      <div
        role="status"
        aria-label={label}
        data-route-suspense-fallback="dialog"
        style={{
          alignItems: "center",
          display: "flex",
          inset: 0,
          justifyContent: "center",
          pointerEvents: "none",
          position: "fixed",
          zIndex: 50,
        }}
      >
        <div
          style={{
            backgroundColor: "var(--goat2-canvas, #FFFFFF)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            borderRadius: 12,
            height: 120,
            width: 320,
          }}
        />
      </div>
    );
  }

  return (
    <div
      role="status"
      aria-label={label}
      data-route-suspense-fallback="page"
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
        boxSizing: "border-box",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        gap: 16,
        height: "100%",
        minHeight: 0,
        minWidth: 0,
        padding: "28px 36px",
        width: "100%",
      }}
    >
      <div
        style={{
          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
          borderRadius: 6,
          height: 22,
          maxWidth: 220,
          width: "32%",
        }}
      />
      <div
        style={{
          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: 10,
          height: 96,
          maxWidth: 680,
          opacity: 0.75,
          width: "100%",
        }}
      />
      <div
        style={{
          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: 10,
          height: 96,
          maxWidth: 680,
          opacity: 0.55,
          width: "100%",
        }}
      />
    </div>
  );
}
