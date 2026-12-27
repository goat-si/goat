import { Button } from "../../components/ui/button";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { beginNewThreadDraft } from "../../newThreadDraft.ts";
import { usePalettePort } from "../../palette/palettePort.ts";

export function WorkspaceSwitchNotice({ reason }: { reason: "blocked" | "consent" }) {
  const locale = useWebLocale();
  const port = usePalettePort();
  // Navigation only. Never fork, resolve the pending input, or copy the refused selection.
  const openDraft = () => {
    if (!port) return;
    const intent = { intent: "default" } as const;
    beginNewThreadDraft(intent);
    port.openNewThread(intent);
  };
  return (
    <div data-workspace-switch-refusal="" data-composer-lane="" role="alert"
      style={{
        display: "flex", flexWrap: "wrap", alignItems: "center", gap: 10,
        marginBottom: 8, padding: "10px 12px", fontSize: 13, lineHeight: 1.5,
        border: "1px solid var(--goat2-border, #d1d5db)", borderRadius: 10,
        background: "var(--surface-card)", color: "var(--goat2-fg, inherit)",
        fontFamily: "system-ui, sans-serif",
      }}>
      <span style={{ flex: "1 1 224px", minWidth: 0, wordBreak: "keep-all", overflowWrap: "anywhere" }}>
        {webT(reason === "blocked" ? "modelChip.error.workspaceBlocked" : "modelChip.error.workspaceConsent", undefined, locale)}
      </span>
      {port && <Button type="button" size="xs" variant="outline" onClick={openDraft}
        style={{ cursor: "pointer", border: "1px solid var(--goat2-border, #d1d5db)", borderRadius: 7,
          background: "transparent", color: "inherit", padding: "5px 10px", fontSize: 13, fontWeight: 600 }}>
        {webT("ux.sidebar.newChat", undefined, locale)}
      </Button>}
    </div>
  );
}
