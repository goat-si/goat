// #5664: what the model picker shows when no provider is on (a fresh setup that skipped "Which agents would you like to
// connect?"): a model needs a provider, and the way to add one, in place of an empty Favorites list. Send keeps the draft
// and opens the picker (bot-home/BotWelcomeModel.test.tsx); this says why. Another machine's picker names that machine.
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "./ui.tsx";

export function NoProvidersPanel({ remote, onAdd }: { readonly remote: boolean; /** null in a window without Settings to open. */ readonly onAdd: (() => void) | null }) {
  const t = useWebT();
  return (
    <div data-no-providers="" style={{ display: "flex", flexDirection: "column", gap: 4, paddingBottom: 12, paddingInline: 10, paddingTop: 10 }}>
      <span style={text(14, INK, 600)}>{t("providers.modelChip.noProvidersTitle")}</span>
      <span style={text(12, MUTED)}>{t(remote ? "providers.modelChip.noProvidersRemote" : "providers.modelChip.noProvidersBody")}</span>
      {remote || onAdd === null ? null : (
        <div style={{ display: "flex", gap: 6, marginTop: 8 }}>
          <button type="button" data-no-providers-add="" onClick={onAdd}
            style={{ all: "unset", alignItems: "center", backgroundColor: INK, borderRadius: "calc(var(--radius-control) - 2px)", cursor: "pointer", display: "flex", height: 28, paddingInline: 12 }}>
            <span style={text(12, "var(--goat2-primary-ink)", 600)}>{t("providers.addProvider")}</span>
          </button>
        </div>
      )}
    </div>
  );
}
