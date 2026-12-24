// Settings › Providers Code Mode control (D-2026-12-01-R §9.2): per-instance Auto / Off toggle.
import type { ProviderCodeMode, ServerProviderEntry } from "./wire.ts";
import { useAction, useProviderCall } from "./context.tsx";
import { ErrorLine, FAINT, INK, MUTED, Row, Section, text } from "./ui.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";

const CODE_MODE_OPTIONS: ReadonlyArray<{ readonly value: ProviderCodeMode; readonly labelKey: WebTranslationKey }> = [
  { value: "auto", labelKey: "providers.codeMode.auto" },
  { value: "off", labelKey: "providers.state.off" },
];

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
  const tr = useWebT();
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
    <Section title={tr("providers.codeMode.title")}>
      <Row
        label={tr("providers.codeMode.title")}
        actions={(
          <div
            role="group"
            aria-label={tr("providers.codeMode.title")}
            data-code-mode-control=""
            style={{
              display: "inline-flex",
              alignItems: "center",
              padding: 2,
              borderRadius: "calc(var(--radius-control) - 2px)",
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
                    borderRadius: "max(1px, calc(var(--radius-control) - 4px))",
                    cursor: busy ? "default" : "pointer",
                    opacity: busy ? 0.55 : 1,
                    backgroundColor: selected ? INK : "transparent",
                    ...text(12, fg, selected ? 600 : 500),
                  }}
                >
                  {tr(option.labelKey)}
                </button>
              );
            })}
          </div>
        )}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={text(12, FAINT)}>{tr("providers.codeMode.description")}</span>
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
