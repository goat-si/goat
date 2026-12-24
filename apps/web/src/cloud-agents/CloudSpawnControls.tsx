// What a person can choose for a cloud session. Every entry comes from the provider's own answer. A row the provider does not support
// keeps its place, dimmed, and says who decides.
import { useId, type ReactNode } from "react";
import type { CloudAgentCapabilities } from "@goat2/contracts-rs";
import { Input } from "../components/ui/input.tsx";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../components/ui/select.tsx";
import { useWebT } from "../i18n/index.ts";
import { changeCloudChoices } from "./cloudDraftStore.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { currentChoices, limitCents, limitLost, presetFacts, systemLabel, type CloudChoices } from "./cloudSpawn.ts";
import type { CloudTarget } from "./cloudTargets.ts";
import "../i18n/groups/cloudAgents.ts";

interface Option { readonly value: string; readonly label: string; readonly detail?: string }
/** A choice of the provider's own default. No id of a provider is empty. */
const DEFAULT = "";

function Row({ label, id, children }: { readonly label: string; readonly id: string; readonly children: ReactNode }) {
  return (
    <div className="flex min-h-7 items-center justify-between gap-3">
      <span id={id} className="shrink-0 text-muted-foreground text-xs">{label}</span>
      {children}
    </div>
  );
}

function Choice({ name, label, options, value, fallback, onPick }: {
  readonly name: string; readonly label: string; readonly options: ReadonlyArray<Option>; readonly value: string | null;
  readonly fallback: string; readonly onPick: (value: string | null) => void;
}) {
  const id = useId();
  const chosen = options.find((option) => option.value === value);
  return (
    <Row label={label} id={id}>
      <Select value={value ?? DEFAULT} disabled={options.length === 0} onValueChange={(next) => onPick(next === DEFAULT || next === null ? null : next)}>
        <SelectTrigger size="xs" variant="ghost" className="min-w-0 max-w-60" aria-labelledby={id} data-cloud-option={name}>
          <SelectValue>{chosen?.label ?? fallback}</SelectValue>
        </SelectTrigger>
        <SelectPopup align="end" alignItemWithTrigger={false}>
          <SelectItem value={DEFAULT}>{fallback}</SelectItem>
          {options.map((option) => (
            <SelectItem key={option.value} value={option.value}>
              <span className="flex flex-col">
                <span>{option.label}</span>
                {option.detail ? <span className="text-muted-foreground text-xs">{option.detail}</span> : null}
              </span>
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
    </Row>
  );
}

export function CloudSpawnControls({ target, choices, capabilities }: { readonly target: CloudTarget; readonly choices: CloudChoices; readonly capabilities: CloudAgentCapabilities | null }) {
  const t = useWebT();
  const limitId = useId();
  const provider = cloudProviderMeta(target.providerId).label;
  const now = currentChoices(choices, capabilities);
  const model = capabilities?.models.find((entry) => entry.id === now.model);
  const decides = t("cloudAgents.option.provider", { provider });
  const byDefault = (options: ReadonlyArray<unknown>) => (options.length > 0 ? t("cloudAgents.option.default") : decides);
  const models = (capabilities?.models ?? []).map((entry) => ({ value: entry.id, label: entry.label ?? entry.id }));
  const efforts = (model?.efforts ?? []).map((effort) => ({ value: effort, label: effort }));
  const machines = (capabilities?.vmPresets ?? []).map((preset) => ({
    value: preset.id, label: preset.label, detail: presetFacts(preset, (gb) => t("cloudAgents.option.disk", { gb })),
  }));
  const systems = (capabilities?.operatingSystems ?? []).map((system) => ({ value: system, label: systemLabel(system) }));
  const limited = capabilities?.spendingLimit === true;
  const invalid = limitCents(now.limit) === "invalid";
  // A limit that cannot be kept stays in view, so a person can take it out.
  const lost = limitLost(choices, capabilities);
  return (
    <div className="flex flex-col gap-1" data-cloud-options="">
      <Choice name="model" label={t("cloudAgents.option.model")} options={models} value={now.model} fallback={byDefault(models)}
        onPick={(next) => changeCloudChoices({ model: next, effort: null })} />
      <Choice name="effort" label={t("cloudAgents.option.effort")} options={efforts} value={now.effort}
        fallback={models.length > 0 && !model ? t("cloudAgents.option.effortNeedsModel") : byDefault(efforts)} onPick={(next) => changeCloudChoices({ effort: next })} />
      <Choice name="machine" label={t("cloudAgents.option.machine")} options={machines} value={now.vmPreset} fallback={byDefault(machines)}
        onPick={(next) => changeCloudChoices({ vmPreset: next })} />
      <Choice name="system" label={t("cloudAgents.option.system")} options={systems} value={now.operatingSystem} fallback={byDefault(systems)}
        onPick={(next) => changeCloudChoices({ operatingSystem: next })} />
      <Row label={t("cloudAgents.limit.label")} id={limitId}>
        <Input size="compact" className="w-32" inputMode="decimal" disabled={!limited && !lost} value={choices.limit} aria-labelledby={limitId} aria-invalid={invalid || lost || undefined}
          placeholder={limited ? t("cloudAgents.limit.none") : decides} data-cloud-option="limit" onChange={(event) => changeCloudChoices({ limit: event.target.value })} />
      </Row>
      {invalid ? <p role="alert" className="text-(--signal-danger) text-xs">{t("cloudAgents.limit.invalid")}</p> : null}
      {lost ? <p role="alert" data-cloud-limit-lost="" className="text-(--signal-danger) text-xs">{t("cloudAgents.limit.unsupported", { provider })}</p> : null}
      {target.providerId === "antigravityCloud" ? (
        <p data-cloud-advisory="antigravity" className="pt-1 text-muted-foreground text-xs leading-[17px]">{t("cloudAgents.advisory.antigravity")}</p>
      ) : null}
    </div>
  );
}
