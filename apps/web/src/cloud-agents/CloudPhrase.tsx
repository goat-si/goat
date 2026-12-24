// The model phrase of a cloud start: the provider's mark, the model and the effort. It opens the same panel as the second row.
import { ProviderGlyph } from "@goat2/provider-icons";
import { ComposerControl, ComposerControlChevron } from "../components/chat/ComposerControl.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { changeCloudDraft, useCloudDraft } from "./cloudDraftStore.ts";
import { useCloudAccounts } from "./cloudOverviews.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { currentChoices } from "./cloudSpawn.ts";
import { capabilitiesOf } from "./cloudTargets.ts";
import "../i18n/groups/cloudAgents.ts";

export function CloudPhrase({ client }: { readonly client: HostClient }) {
  const t = useWebT();
  const { target, choices } = useCloudDraft();
  const accounts = useCloudAccounts(client);
  if (!target) return null;
  const can = capabilitiesOf(accounts, target);
  const chosen = currentChoices(choices, can);
  const { label, driver } = cloudProviderMeta(target.providerId);
  const model = can?.models.find((entry) => entry.id === chosen.model);
  return (
    <ComposerControl data-cloud-phrase="" className="min-w-0 shrink" aria-label={t("cloudAgents.option.model")} onClick={() => changeCloudDraft({ panelOpen: true })}>
      <ProviderGlyph driver={driver} size={14} />
      <span className="min-w-0 truncate" data-composer-control-label="">
        {[model?.label ?? chosen.model ?? t("cloudAgents.option.defaultModel", { provider: label }), chosen.effort].filter(Boolean).join(" · ")}
      </span>
      <ComposerControlChevron />
    </ComposerControl>
  );
}
