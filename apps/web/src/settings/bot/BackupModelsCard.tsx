// Settings > Bots > Model (S5c-C2, PRD v3 §2.4 B1, bot-settings-spec §3.2 #2): backup models. The default posture is
// "Ask before switching": an empty approvedFallbacks list, so the bot never changes model by itself. On a host that runs
// the bot model policy (host_status.botModelPolicy, S5c-C1b) the person may pre-approve up to four backups, tried in order;
// one on another provider needs an explicit agreement first, recorded as consent {fromProvider, selection, consentedAt,
// scope: "bot_fallback"}. A host without the policy gets no approvedFallbacks on update_bot, and the card says why.
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { useId, useState, type ReactNode } from "react";
import {
  APPROVED_FALLBACKS_LIMIT,
  approvedFallbacksFields,
  approvedFallbacksProblem,
  botApprovedFallbacks,
  providerConsent,
  sameSelection,
  type BotProfile,
  type ModelSelection,
  type PolicyApprovedFallback,
  type ServerProviderEntry,
} from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useBotModelPolicySupported } from "../../host/botModelPolicyCapability.ts";
import { useProviderEntries } from "../../providers/context.tsx";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { BORDER, BotCard, FieldLabel, InlineError, Note, SUBTLE, fieldStyle, useCardCommand } from "./ui.tsx";

const providerLabel = (entries: ReadonlyArray<ServerProviderEntry> | null, id: string) =>
  entries?.find((e) => e.instanceId === id)?.displayName?.trim() || entries?.find((e) => e.instanceId === id)?.accountName?.trim() || id;
const modelLabel = (entries: ReadonlyArray<ServerProviderEntry> | null, s: ModelSelection) =>
  entries?.find((e) => e.instanceId === s.instanceId)?.probe.models.find((m) => m.slug === s.model)?.name?.trim() || s.model;

const PROBLEM_KEYS = {
  too_many: "settings.bot.backups.tooManyOther",
  duplicate: "settings.bot.backups.duplicate",
  same_as_bot: "settings.bot.backups.same",
  consent_missing: "settings.bot.backups.consentMissing",
} as const satisfies Record<NonNullable<ReturnType<typeof approvedFallbacksProblem>>, string>;

const limitKey = (count: number) => count === 1 ? "settings.bot.backups.tooManyOne" : "settings.bot.backups.tooManyOther";

const keyOf = (s: ModelSelection) => s.instanceId + "::" + s.model;

export function BackupModelsCard({ bot, selection, editable }: { bot: BotProfile; selection: ModelSelection; editable: boolean }): ReactNode {
  const t = useWebT();
  const locale = useWebLocale();
  const ids = useId();
  const client = useClient();
  const supported = useBotModelPolicySupported(client);
  const entries = useProviderEntries();
  const cmd = useCardCommand(bot.botId + ":backups");
  const saved = botApprovedFallbacks(bot);
  const [draft, setDraft] = useState<PolicyApprovedFallback[] | null>(null);
  const [choice, setChoice] = useState("");
  const [asking, setAsking] = useState<ModelSelection | null>(null);
  const list = draft ?? saved;
  const dirty = draft !== null && (draft.length !== saved.length || draft.some((e, i) => !saved[i] || !sameSelection(e.selection, saved[i].selection)));
  const problem = approvedFallbacksProblem(selection, list);
  const full = list.length >= APPROVED_FALLBACKS_LIMIT;
  const options = (entries ?? []).filter((e) => e.enabled).flatMap((e) =>
    e.probe.models
      .map((m): ModelSelection => ({ instanceId: e.instanceId, model: m.slug }))
      .filter((s) => !sameSelection(s, { instanceId: selection.instanceId, model: selection.model }) && !list.some((x) => x.selection.instanceId === s.instanceId && x.selection.model === s.model))
      .map((s) => ({ selection: s, entry: e })),
  );
  const picked = options.find((o) => keyOf(o.selection) === choice)?.selection ?? null;
  const add = (entry: PolicyApprovedFallback) => { setDraft([...list, entry]); setChoice(""); setAsking(null); cmd.setError(null); };
  const onAdd = () => {
    if (!picked || full) return;
    if (picked.instanceId === selection.instanceId) add({ selection: picked });
    else setAsking(picked);
  };
  const remove = (i: number) => { setDraft(list.filter((_, j) => j !== i)); cmd.setError(null); };
  const save = async () => {
    if (!dirty || problem || !editable || cmd.busy || supported !== true) return;
    const sent = draft ?? [];
    const r = await cmd.run({ type: "update_bot", botId: bot.botId, ...approvedFallbacksFields(supported, sent) });
    if (r?.ok) setDraft(null);
  };

  if (supported !== true) {
    return (
      <BotCard title={t("settings.bot.backups.title")} data="backup-models" description={t("settings.bot.backups.subtitle")}>
        <Posture name={bot.name} />
        <Note>{supported === false
          ? t("settings.bot.backups.unsupported", { name: bot.name })
          : t("settings.bot.backups.connect")}</Note>
      </BotCard>
    );
  }

  return (
    <BotCard title={t("settings.bot.backups.title")} data="backup-models" busy={cmd.busy} unsaved={dirty}
      description={t("settings.bot.backups.description", { name: bot.name })}
      footer={<>
        {problem ? <InlineError>{t(problem === "too_many" ? limitKey(APPROVED_FALLBACKS_LIMIT) : PROBLEM_KEYS[problem], { count: APPROVED_FALLBACKS_LIMIT })}</InlineError> : cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => { setDraft(null); setAsking(null); cmd.setError(null); }} disabled={!dirty || cmd.busy}>{t("settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || Boolean(problem) || !editable || cmd.busy}>{cmd.busy ? t("settings.memory.editor.saving") : t("common.memoryEditorSave")}</Button>
      </>}>
      {list.length === 0 ? <Posture name={bot.name} /> : (
        <ol aria-label={t("settings.bot.backups.listAria")} data-backup-list="" style={{ display: "flex", flexDirection: "column", gap: 6, listStyle: "none", margin: 0, padding: 0 }}>
          {list.map((e, i) => {
            const other = e.selection.instanceId !== selection.instanceId;
            return (
              <li key={keyOf(e.selection)} data-backup-model={keyOf(e.selection)}
                style={{ alignItems: "center", backgroundColor: "var(--surface-code-well)", borderRadius: "var(--radius-control)", display: "flex", gap: 10, justifyContent: "space-between", padding: "8px 12px" }}>
                <div style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
                  <span style={text(13, INK, 500)}>{i + 1}. {modelLabel(entries, e.selection)}</span>
                  <span style={text(12, MUTED)}>
                    {other
                      ? e.consent
                        ? t("settings.bot.backups.otherAgreed", { provider: providerLabel(entries, e.selection.instanceId), date: new Date(e.consent.consentedAt).toLocaleDateString(locale) })
                        : t("settings.bot.backups.otherProvider", { provider: providerLabel(entries, e.selection.instanceId) })
                      : providerLabel(entries, e.selection.instanceId)}
                  </span>
                </div>
                <Button onClick={() => remove(i)} disabled={!editable || cmd.busy} label={t("settings.bot.backups.remove", { model: modelLabel(entries, e.selection) })}>{t("settings.memory.file.remove")}</Button>
              </li>
            );
          })}
        </ol>
      )}
      {asking ? (
        <div role="group" aria-labelledby={ids + "consent"} data-backup-consent=""
          style={{ backgroundColor: "var(--surface-code-well)", borderRadius: "var(--radius-control)", display: "flex", flexDirection: "column", gap: 8, padding: "12px 14px" }}>
          <div id={ids + "consent"} style={text(13, INK, 600)}>
            {t("settings.bot.backups.ask", { name: bot.name, model: modelLabel(entries, asking), provider: providerLabel(entries, asking.instanceId) })}
          </div>
          <div style={text(12, MUTED)}>
            {t("settings.bot.backups.consent", { name: bot.name, target: providerLabel(entries, asking.instanceId), source: providerLabel(entries, selection.instanceId) })}
          </div>
          <div data-backup-consent-note="" style={text(12, MUTED)}>
            {t("settings.bot.backups.consentNote")}
          </div>
          <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <Button onClick={() => setAsking(null)}>{t("settings.memory.editor.cancel")}</Button>
            <Button primary onClick={() => add({ selection: asking, consent: providerConsent(selection.instanceId, asking, "bot_fallback", new Date()) })}>
              {t("settings.bot.backups.allow", { provider: providerLabel(entries, asking.instanceId) })}
            </Button>
          </div>
        </div>
      ) : null}
      <div style={{ alignItems: "flex-end", display: "flex", gap: 8 }}>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <FieldLabel htmlFor={ids + "pick"}>{t("settings.bot.backups.addModel")}</FieldLabel>
          <select className="goat2-select" id={ids + "pick"} aria-label={t("settings.bot.backups.addModel")} value={choice} disabled={!editable || full || asking !== null || cmd.busy}
            onChange={(e) => setChoice(e.target.value)} style={{ ...fieldStyle(!editable || full), paddingRight: 28 }}>
            <option value="">{full ? t(limitKey(APPROVED_FALLBACKS_LIMIT), { count: APPROVED_FALLBACKS_LIMIT }) : t("providers.modelChip.choose")}</option>
            {(entries ?? []).filter((e) => e.enabled).map((e) => {
              const rows = options.filter((o) => o.entry === e);
              return rows.length === 0 ? null : (
                <optgroup key={e.instanceId} label={e.instanceId === selection.instanceId ? providerLabel(entries, e.instanceId) : t("settings.bot.backups.otherGroup", { provider: providerLabel(entries, e.instanceId) })}>
                  {rows.map((o) => <option key={keyOf(o.selection)} value={keyOf(o.selection)}>{modelLabel(entries, o.selection)}</option>)}
                </optgroup>
              );
            })}
          </select>
        </div>
        <Button onClick={onAdd} disabled={!editable || full || !picked || asking !== null || cmd.busy}>{t("providers.action.add")}</Button>
      </div>
    </BotCard>
  );
}

function Posture({ name }: { name: string }) {
  const t = useWebT();
  return (
    <div data-backup-posture="ask" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      <span style={text(13, INK, 500)}>{t("settings.bot.backups.postureTitle")}</span>
      <span style={text(12, MUTED)}>{t("settings.bot.backups.posture", { name })}</span>
    </div>
  );
}
