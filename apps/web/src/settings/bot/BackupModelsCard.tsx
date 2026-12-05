// Settings > Bots > Model (S5c-C2, PRD v3 §2.4 B1, bot-settings-spec §3.2 #2): backup models. The default posture is
// "Ask before switching": an empty approvedFallbacks list, so the bot never changes model by itself. On a host that runs
// the bot model policy (host_status.botModelPolicy, S5c-C1b) the person may pre-approve up to four backups, tried in order;
// one on another provider needs an explicit agreement first, recorded as consent {fromProvider, selection, consentedAt,
// scope: "bot_fallback"}. A host without the policy gets no approvedFallbacks on update_bot, and the card says why.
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
  entries?.find((e) => e.instanceId === id)?.displayName?.trim() || id;
const modelLabel = (entries: ReadonlyArray<ServerProviderEntry> | null, s: ModelSelection) =>
  entries?.find((e) => e.instanceId === s.instanceId)?.probe.models.find((m) => m.slug === s.model)?.name?.trim() || s.model;

const PROBLEM_TEXT: Record<NonNullable<ReturnType<typeof approvedFallbacksProblem>>, string> = {
  too_many: "Up to " + APPROVED_FALLBACKS_LIMIT + " backup models.",
  duplicate: "Each backup model can be listed once.",
  same_as_bot: "A backup can't be the bot's own model.",
  consent_missing: "A backup on another provider needs your agreement first.",
};

const keyOf = (s: ModelSelection) => s.instanceId + "::" + s.model;

export function BackupModelsCard({ bot, selection, editable }: { bot: BotProfile; selection: ModelSelection; editable: boolean }): ReactNode {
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
      <BotCard title="Backup models" data="backup-models" description="What happens when this bot's model can't run.">
        <Posture name={bot.name} />
        <Note>{supported === false
          ? "This host can't keep backup models. Update GOAT on it to choose models " + bot.name + " may use instead."
          : "Connect to the host to choose backup models."}</Note>
      </BotCard>
    );
  }

  return (
    <BotCard title="Backup models" data="backup-models" busy={cmd.busy}
      description={"Models " + bot.name + " may use, in this order, when its own model can't run. Each reply says which model answered."}
      footer={<>
        {problem ? <InlineError>{PROBLEM_TEXT[problem]}</InlineError> : cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => { setDraft(null); setAsking(null); cmd.setError(null); }} disabled={!dirty || cmd.busy}>Discard</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || Boolean(problem) || !editable || cmd.busy}>{cmd.busy ? "Saving…" : "Save"}</Button>
      </>}>
      {list.length === 0 ? <Posture name={bot.name} /> : (
        <ol aria-label="Backup models, in the order tried" data-backup-list="" style={{ display: "flex", flexDirection: "column", gap: 6, listStyle: "none", margin: 0, padding: 0 }}>
          {list.map((e, i) => {
            const other = e.selection.instanceId !== selection.instanceId;
            return (
              <li key={keyOf(e.selection)} data-backup-model={keyOf(e.selection)}
                style={{ alignItems: "center", backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 10, display: "flex", gap: 10, justifyContent: "space-between", padding: "8px 12px" }}>
                <div style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
                  <span style={text(13, INK, 500)}>{i + 1}. {modelLabel(entries, e.selection)}</span>
                  <span style={text(12, MUTED)}>
                    {providerLabel(entries, e.selection.instanceId)}
                    {other ? " · another provider" + (e.consent ? ", agreed " + new Date(e.consent.consentedAt).toLocaleDateString() : "") : ""}
                  </span>
                </div>
                <Button onClick={() => remove(i)} disabled={!editable || cmd.busy} label={"Remove " + modelLabel(entries, e.selection)}>Remove</Button>
              </li>
            );
          })}
        </ol>
      )}
      {asking ? (
        <div role="group" aria-labelledby={ids + "consent"} data-backup-consent=""
          style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 10, display: "flex", flexDirection: "column", gap: 8, padding: "12px 14px" }}>
          <div id={ids + "consent"} style={text(13, INK, 600)}>
            Let {bot.name} use {modelLabel(entries, asking)} on {providerLabel(entries, asking.instanceId)}?
          </div>
          <div style={text(12, MUTED)}>
            When {bot.name}'s model can't run, this conversation would go to {providerLabel(entries, asking.instanceId)} instead of {providerLabel(entries, selection.instanceId)}, and {providerLabel(entries, asking.instanceId)}'s data terms would apply to it.
          </div>
          <div data-backup-consent-note="" style={text(12, MUTED)}>
            This host doesn't run a reply on another provider yet, so until it does GOAT asks you instead of switching.
          </div>
          <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <Button onClick={() => setAsking(null)}>Cancel</Button>
            <Button primary onClick={() => add({ selection: asking, consent: providerConsent(selection.instanceId, asking, "bot_fallback", new Date()) })}>
              Allow {providerLabel(entries, asking.instanceId)}
            </Button>
          </div>
        </div>
      ) : null}
      <div style={{ alignItems: "flex-end", display: "flex", gap: 8 }}>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <FieldLabel htmlFor={ids + "pick"}>Add a backup model</FieldLabel>
          <select id={ids + "pick"} aria-label="Add a backup model" value={choice} disabled={!editable || full || asking !== null || cmd.busy}
            onChange={(e) => setChoice(e.target.value)} style={fieldStyle(!editable || full)}>
            <option value="">{full ? "Up to " + APPROVED_FALLBACKS_LIMIT + " backup models" : "Choose a model"}</option>
            {(entries ?? []).filter((e) => e.enabled).map((e) => {
              const rows = options.filter((o) => o.entry === e);
              return rows.length === 0 ? null : (
                <optgroup key={e.instanceId} label={providerLabel(entries, e.instanceId) + (e.instanceId === selection.instanceId ? "" : " (another provider)")}>
                  {rows.map((o) => <option key={keyOf(o.selection)} value={keyOf(o.selection)}>{modelLabel(entries, o.selection)}</option>)}
                </optgroup>
              );
            })}
          </select>
        </div>
        <Button onClick={onAdd} disabled={!editable || full || !picked || asking !== null || cmd.busy}>Add</Button>
      </div>
    </BotCard>
  );
}

function Posture({ name }: { name: string }) {
  return (
    <div data-backup-posture="ask" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      <span style={text(13, INK, 500)}>Ask before switching</span>
      <span style={text(12, MUTED)}>{name} never changes its model on its own. If its model can't run, you choose what to do.</span>
    </div>
  );
}
