// Settings › Providers Code Mode control (D-2026-12-01-R §9.2): per-instance Auto / Off toggle.
import type { ProviderCodeMode, ServerProviderEntry } from "./wire.ts";
import { useAction, useProviderCall } from "./context.tsx";
import { ErrorLine, FAINT, INK, MUTED, Row, Section, text } from "./ui.tsx";

const CODE_MODE_OPTIONS: ReadonlyArray<{ readonly value: ProviderCodeMode; readonly label: string }> = [
  { value: "auto", label: "Auto" },
  { value: "off", label: "Off" },
];

const CODE_MODE_DESCRIPTION = "Auto enables GOAT Code Mode when this provider has no native Code Mode.";

function baseWireInstance(e: ServerProviderEntry) {
  return {
    instanceId: e.instanceId,
    driver: e.driver,
    enabled: e.enabled,
    ...(e.displayName ? { displayName: e.displayName } : {}),
    ...(e.acpAgentId ? { acpAgentId: e.acpAgentId } : {}),
  };
}

export function CodeModeSection({ e }: { e: ServerProviderEntry }) {
  const call = useProviderCall();
  const act = useAction();
  const currentMode: ProviderCodeMode = e.codeMode === "off" ? "off" : "auto";
  const busy = act.busy !== null;

  const setCodeMode = (nextMode: ProviderCodeMode) => {
    if (nextMode === currentMode) return;
    void act.run("code-mode", async () => {
      await call("goat2.setProviderInstance", {
        ...baseWireInstance(e),
        config: { codeMode: nextMode },
      });
    });
  };

  return (
    <Section title="Code Mode">
      <Row
        label="Code Mode"
        actions={(
          <div
            role="group"
            aria-label="Code Mode"
            data-code-mode-control=""
            style={{
              display: "inline-flex",
              alignItems: "center",
              padding: 2,
              borderRadius: 8,
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              boxShadow: "var(--goat2-border-strong, #DFDFDF) 0px 0px 0px 1px inset",
              gap: 2,
            }}
          >
            {CODE_MODE_OPTIONS.map((option) => {
              const selected = currentMode === option.value;
              const fg = selected ? "var(--goat2-primary-ink, #FFFFFF)" : MUTED;
              return (
                <button
                  key={option.value}
                  type="button"
                  aria-pressed={selected}
                  data-code-mode-option={option.value}
                  disabled={busy}
                  onClick={() => setCodeMode(option.value)}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    display: "inline-flex",
                    alignItems: "center",
                    justifyContent: "center",
                    height: 24,
                    minWidth: 48,
                    paddingInline: 10,
                    borderRadius: 6,
                    cursor: busy ? "default" : "pointer",
                    opacity: busy ? 0.55 : 1,
                    backgroundColor: selected ? INK : "transparent",
                    ...text(12, fg, selected ? 600 : 500),
                  }}
                >
                  {option.label}
                </button>
              );
            })}
          </div>
        )}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={text(12, FAINT)}>{CODE_MODE_DESCRIPTION}</span>
          {e.codeModeNote ? (
            <span data-code-mode-note="" style={text(12, MUTED)}>
              {e.codeModeNote}
            </span>
          ) : null}
        </div>
      </Row>
      <ErrorLine error={act.error} />
    </Section>
  );
}
