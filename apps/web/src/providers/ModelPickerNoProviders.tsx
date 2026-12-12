// #5664: what the model picker shows when no provider is on (a fresh setup that skipped "Which agents would you like to
// connect?"): a model needs a provider, and the way to add one, in place of an empty Favorites list. Send keeps the draft
// and opens the picker (bot-home/BotWelcomeModel.test.tsx); this says why. Another machine's picker names that machine.
import { useWebT } from "../i18n/index.ts";
import { openProviders } from "./navigation.ts";
import { INK, MUTED, text } from "./ui.tsx";

export function NoProvidersPanel({ remote, onClose }: { readonly remote: boolean; readonly onClose: () => void }) {
  const t = useWebT();
  return (
    <div data-no-providers="" style={{ display: "flex", flexDirection: "column", gap: 4, paddingBottom: 12, paddingInline: 10, paddingTop: 10 }}>
      <span style={text(14, INK, 600)}>{t("providers.modelChip.noProvidersTitle")}</span>
      <span style={text(12, MUTED)}>{t(remote ? "providers.modelChip.noProvidersRemote" : "providers.modelChip.noProvidersBody")}</span>
      {remote ? null : (
        <div style={{ display: "flex", gap: 6, marginTop: 8 }}>
          <button type="button" data-no-providers-add="" onClick={() => { onClose(); openProviders({ view: "add" }); }}
            style={{ all: "unset", alignItems: "center", backgroundColor: INK, borderRadius: 8, cursor: "pointer", display: "flex", height: 28, paddingInline: 12 }}>
            <span style={text(12, "var(--goat2-primary-ink, #FFFFFF)", 600)}>{t("providers.addProvider")}</span>
          </button>
        </div>
      )}
    </div>
  );
}
