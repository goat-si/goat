// New bot (2PU-1, S2e one-step): live through create_bot (docs/structure/30_wire.md). Name and face come first; Purpose and
// Model sit folded under More options, already filled with their defaults (empty purpose, the saved default model),
// so a bot takes one step to make. The previews are GOAT 1's face engine (surfaces.ts V1BotFaceAt, idle); a member bot
// never wears horns (owner FACE FINAL, PRD b794ff3).
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/bot.ts";
import { useId, useState, useSyncExternalStore, type ReactNode } from "react";
import type { BotFace as Face, MachineRef, ServerProviderEntry } from "@goat2/contracts-rs";
import { createClientWatch, executionMachineBlocksStart } from "@goat2/client";
import { ExecutionMachineNotice, useExecutionMachine } from "../executionMachine.tsx";
import type { HostClient } from "../host/client.ts";
import { readyPoolOwner, type HostStatus, type HostStatusEvent } from "../host/hostStatus.ts";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { recordLastExecutionMachine } from "../lastExecutionMachine.ts";
import { firstHealthyProviderSelection } from "../newThreadDraft.ts";
import { modelLimited, type AccountView } from "../providers/accounts.ts";
import { useDefaultAccounts } from "../providers/accountView.ts";
import { RemoteProvidersScope } from "../providers/RemoteProvidersScope.tsx";
import { V1BotFaceAt } from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import { useClient } from "../host/HostProvider.tsx";
import { useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { ModelChip, selectionToSend, startableSelection, type Selection } from "../providers/ModelChip.tsx";
import { Chevron } from "../providers/ui.tsx";
import { useWebT, webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWelcomeDefault } from "../onboarding/useWelcomeDefault.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { BotFacePicker } from "./BotFacePicker.tsx";
import { openMediaStudio } from "../media-gen/studio.ts";

const FONT = '"Inter", system-ui, sans-serif';
const INK = "var(--goat2-ink, #111113)", MUTED = "var(--goat2-muted, #5E5E64)", BORDER = "var(--goat2-border, #ECECEE)";
const input = { all: "unset", display: "block", width: "100%", color: INK, fontFamily: FONT, fontSize: 14, lineHeight: "20px" } as const;
const label = { color: MUTED, fontFamily: FONT, fontSize: 12, fontWeight: 500, lineHeight: "16px" } as const;
const box = { borderColor: BORDER, borderRadius: "calc(var(--radius-control) - 2px)", borderStyle: "solid", borderWidth: 1, boxSizing: "border-box", paddingBlock: 10, paddingInline: 12 } as const;
const btn = (name: string, onClick: () => void): P.El => ({ role: "button", tabIndex: 0, "aria-label": name, onClick, onKeyDown: (e) => { if (!isImeComposingEvent(e) && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); onClick(); } } });

function TextButton({ el, children, primary = false }: { el: P.El; children: ReactNode; primary?: boolean }) {
  return (
    <div {...el} style={{ alignItems: "center", backgroundColor: primary ? INK : undefined, borderColor: primary ? INK : BORDER, borderRadius: "calc(var(--radius-control) - 2px)", borderStyle: "solid", borderWidth: 1, boxSizing: "border-box", cursor: el["aria-disabled"] ? "default" : "pointer", opacity: el["aria-disabled"] ? 0.5 : 1, display: "flex", height: 36, paddingInline: 14 }}>
      <span style={{ color: primary ? "var(--goat2-primary-ink, #FFFFFF)" : INK, fontFamily: FONT, fontSize: 14, fontWeight: primary ? 500 : 400, lineHeight: "18px" }}>{children}</span>
    </div>
  );
}

interface SavedNewBotDraft {
  readonly name: string;
  readonly purpose: string;
  readonly face: Face;
  readonly modelSelection: Selection | null;
  readonly pickedMachine: MachineRef | null | undefined;
}

// Preserved when the user jumps out of New Bot to Media Studio or Settings > Providers so unsaved form input is not lost.
let preservedMediaSetupDraft: SavedNewBotDraft | null = null;
function takePreservedMediaSetupDraft(): SavedNewBotDraft | null {
  const saved = preservedMediaSetupDraft;
  preservedMediaSetupDraft = null;
  return saved;
}
function savePreservedMediaSetupDraft(draft: SavedNewBotDraft): void {
  preservedMediaSetupDraft = draft;
}
function clearPreservedMediaSetupDraft(): void {
  preservedMediaSetupDraft = null;
}

interface NewBotProps {
  onClose: () => void;
  onCreated: (botId: string, machine?: MachineRef, threadId?: string) => void;
  initial?: Partial<{ name: string; purpose: string; face: Face; modelSelection: Selection }> | undefined;
  /** Settings already supplies its own scoped client and providers, including an explicit local scope. */
  scopedMachine?: MachineRef | null;
}

// Keep the person's work when a change of machine replaces the entire provider scope.
function useBotDraft(initial: NewBotProps["initial"]) {
  const [restoredDraft] = useState<SavedNewBotDraft | null>(() => (initial ? null : takePreservedMediaSetupDraft()));
  const [name, setName] = useState(initial?.name ?? restoredDraft?.name ?? "");
  const [purpose, setPurpose] = useState(initial?.purpose ?? restoredDraft?.purpose ?? "");
  const [face, setFace] = useState<Face>({ ...(initial?.face ?? restoredDraft?.face ?? { shape: "squircle", color: "goat" }), goat: false });
  const [pickedSelection, setPickedSelection] = useState<Selection | null>(initial?.modelSelection ?? restoredDraft?.modelSelection ?? null);
  const [pickedMachine, setPickedMachine] = useState(restoredDraft?.pickedMachine);
  const [moreOpen, setMoreOpen] = useState(Boolean(initial?.purpose ?? restoredDraft?.purpose));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return { name, setName, purpose, setPurpose, face, setFace, pickedSelection, setPickedSelection, moreOpen, setMoreOpen,
    pickedMachine, setPickedMachine, error, setError, busy, setBusy };
}

type Draft = ReturnType<typeof useBotDraft>;

export function NewBotDialog(props: NewBotProps) {
  const draft = useBotDraft(props.initial);
  return props.scopedMachine !== undefined
    ? <NewBotForm {...props} draft={draft} machine={props.scopedMachine} blocked={false} />
    : <NewBotDestination {...props} draft={draft} />;
}

type HostPoolState =
  | { readonly kind: "standalone" }
  | { readonly kind: "waiting" }
  | { readonly kind: "local" }
  | { readonly kind: "remote"; readonly nodeId: string };

const STANDALONE_POOL: HostPoolState = { kind: "standalone" };
const WAITING_POOL: HostPoolState = { kind: "waiting" };
const LOCAL_POOL: HostPoolState = { kind: "local" };
const poolWatch = createClientWatch<"pool", string>();

function readHostPoolRaw(status: HostStatus | null, event: HostStatusEvent): string {
  if (event === "error") return "standalone";
  if (status === null) return "waiting";
  const owner = readyPoolOwner(status);
  if (owner === null) return "standalone";
  if (owner === "waiting") return "waiting";
  return status.poolMain === undefined ? "local" : `remote:${owner.nodeId}`;
}

function parseHostPoolRaw(raw: string): HostPoolState {
  if (raw === "standalone") return STANDALONE_POOL;
  if (raw === "waiting") return WAITING_POOL;
  if (raw === "local") return LOCAL_POOL;
  return { kind: "remote", nodeId: raw.slice("remote:".length) };
}

function useHostPoolState(client: HostClient): HostPoolState {
  const hasWatch = typeof client.watchHostStatus === "function";
  const raw = useSyncExternalStore(
    (onChange) =>
      hasWatch
        ? poolWatch.subscribe(
            client,
            "pool",
            (emit) => client.watchHostStatus((status, event) => emit(readHostPoolRaw(status, event))),
            onChange,
          )
        : () => {},
    () => (hasWatch ? (poolWatch.read(client, "pool") ?? "waiting") : "standalone"),
    () => "standalone",
  );
  return parseHostPoolRaw(raw);
}

function NewBotDestination(props: NewBotProps & { draft: Draft }) {
  const t = useWebT();
  const client = useClient();
  const remoteBots = useHostCapability(client, "remoteBots");
  const pool = useHostPoolState(client);
  const { pickedMachine: picked, setPickedMachine } = props.draft;
  const { resolved, rows, localName, fleetKnown } = useExecutionMachine(picked);
  const [choosing, setChoosing] = useState(false);

  if (pool.kind !== "standalone") {
    const hubRow = pool.kind === "remote" ? rows.find((r) => r.machine?.nodeId === pool.nodeId) : undefined;
    const machine: MachineRef | null =
      pool.kind === "remote" && fleetKnown && hubRow?.available
        ? { nodeId: pool.nodeId, name: hubRow.name }
        : null;
    const blocked =
      pool.kind === "waiting" ||
      (pool.kind === "remote" && (!fleetKnown || !hubRow?.available));
    const unsupported = machine !== null && remoteBots !== true;
    const notice =
      pool.kind === "waiting" || (pool.kind === "remote" && !fleetKnown)
        ? t("app.executionMachine.pending")
        : pool.kind === "remote" && !hubRow
          ? t("app.executionMachine.removedReason", { machine: pool.nodeId })
          : pool.kind === "remote" && hubRow && !hubRow.available
            ? t("app.executionMachine.offlineReason", { machine: hubRow.name })
            : unsupported
              ? remoteBots === null
                ? t("app.executionMachine.pending")
                : t("app.executionMachine.update", { machine: localName })
              : null;
    const picker = notice ? (
      <div style={{ display: "flex", flexDirection: "column", gap: 8, paddingInline: 24, paddingBottom: 12 }}>
        <span role="status" className="goat-machine-notice">{notice}</span>
      </div>
    ) : null;
    const form = <NewBotForm {...props} machine={machine} blocked={blocked || unsupported} picker={picker} recordLast={false} />;
    return machine && remoteBots ? <RemoteProvidersScope key={machine.nodeId} machine={machine}>{form}</RemoteProvidersScope> : form;
  }

  const machine = resolved.kind === "remote"
    ? { nodeId: resolved.nodeId, name: resolved.name } : null;
  const blocked = executionMachineBlocksStart(resolved);
  const unsupported = machine !== null && remoteBots !== true;
  const pick = (next: MachineRef | null) => {
    setPickedMachine(next);
    setChoosing(false);
    const previous = picked === undefined ? machine : picked;
    if (next?.nodeId !== previous?.nodeId) props.draft.setPickedSelection(null);
    props.draft.setError(null);
  };
  const canChoose = remoteBots && rows.length > 1;
  const picker = canChoose || blocked || unsupported ? <div style={{ display: "flex", flexDirection: "column", gap: 8, paddingInline: 24, paddingBottom: 12 }}>
    {canChoose && <label style={{ ...label, display: "flex", alignItems: "center", gap: 12 }}>
      {t("app.executionMachine.runsOn")}
      <select style={{ ...box, flex: 1, minWidth: 0, fontFamily: FONT, fontSize: 13, color: INK, background: "var(--surface-well)" }}
        aria-label={t("app.executionMachine.runsOn")} disabled={props.draft.busy}
        value={blocked ? "" : machine?.nodeId ?? rows[0].key}
        onChange={event => { const row = rows.find(r => r.key === event.currentTarget.value); if (row) pick(row.machine); }}>
        {blocked && <option value="" disabled>—</option>}
        {rows.map(row => <option key={row.key} value={row.key} disabled={!row.available}>
          {row.name}{row.available ? "" : " · " + t("app.executionMachine.offline")}
        </option>)}
      </select>
    </label>}
    {blocked && <ExecutionMachineNotice resolved={resolved} onLocal={() => pick(null)} onChoose={() => setChoosing(true)} />}
    {choosing && blocked && <div className="goat-machine-notice" role="group" aria-label={t("app.executionMachine.choose")}>
      {rows.filter(row => row.available && (!row.machine || remoteBots)).map(row =>
        <button type="button" key={row.key} className="goat-machine-action" onClick={() => pick(row.machine)}>{row.name}</button>)}
    </div>}
    {unsupported && <span role="status" className="goat-machine-notice">
      {remoteBots === null ? t("app.executionMachine.pending") : t("app.executionMachine.update", { machine: localName })}{" "}
      <button type="button" className="goat-machine-action" onClick={() => pick(null)}>{t("app.executionMachine.useLocal")}</button>
    </span>}
  </div> : null;
  const form = <NewBotForm {...props} machine={machine} blocked={blocked || unsupported} picker={picker} />;
  return machine && remoteBots ? <RemoteProvidersScope key={machine.nodeId} machine={machine}>{form}</RemoteProvidersScope> : form;
}

// client_settings_get reads only the connected host. Use the remote provider's marked
// default, or its first model when the catalog does not mark one.
function remoteBotDefault(entries: readonly ServerProviderEntry[] | null, view: AccountView): Selection | null {
  const first = firstHealthyProviderSelection(entries, view);
  if (!first) return null;
  const provider = entries?.find(entry => entry.instanceId === first.instanceId);
  const preferred = provider?.probe.models.find(model => model.isDefault && !modelLimited(provider, model.slug, 0));
  return preferred ? { ...first, model: preferred.slug } : first;
}

function NewBotForm({ onClose, onCreated, scopedMachine, draft, machine, blocked, picker, recordLast = true }: NewBotProps & {
  draft: Draft; machine: MachineRef | null; blocked: boolean; picker?: ReactNode; recordLast?: boolean;
}) {
  const t = useWebT();
  const client = useClient();
  const ids = useId();
  const providerEntries = useProviderEntries();
  const providersRefused = useProvidersRefused();
  const { name, setName, purpose, setPurpose, face, setFace, pickedSelection, setPickedSelection, moreOpen, setMoreOpen,
    error, setError, busy, setBusy } = draft;
  const dismissDialog = () => {
    clearPreservedMediaSetupDraft();
    onClose();
  };
  // Leaving for a setup page: the dialog covers the whole window, so it closes and keeps what was typed.
  const leaveForSetup = () => {
    savePreservedMediaSetupDraft({ name, purpose, face, modelSelection: pickedSelection, pickedMachine: draft.pickedMachine });
    onClose();
  };
  // Keep an explicit pick even if it disappears so submit explains why it cannot be used.
  const savedDefault = useWelcomeDefault(machine === null && !blocked);
  const accountView = useDefaultAccounts({ elsewhere: machine !== null, machine });
  const selection = pickedSelection ?? (machine ? remoteBotDefault(providerEntries, accountView) : savedDefault);
  const modelName = selection
    ? providerEntries?.find((e) => e.instanceId === selection.instanceId)?.probe.models.find((m) => m.slug === selection.model)?.name ?? selection.model
    : webT("welcome.defaults.chooseModel");
  const create = async () => {
    if (busy || blocked) return;
    if (!name.trim()) { setError(t("settings.bot.identity.nameMissing")); return; }
    setBusy(true); setError(null);
    // The bot's model must be one an enabled provider lists now (startableSelection); otherwise say why.
    const startable = startableSelection(selection, providerEntries, providersRefused);
    if (!startable.ok) { setBusy(false); setError(startable.reason); return; }
    const modelSelection = selectionToSend(startable.selection, providerEntries ?? []);
    const r = await client.command({ type: "create_bot", name: name.trim(), purpose: purpose.trim(), face, modelSelection,
      ...(machine && scopedMachine === undefined ? { machine } : {}) });
    setBusy(false);
    if (r.ok && r.value?.botId) {
      clearPreservedMediaSetupDraft();
      if (recordLast) recordLastExecutionMachine(machine?.nodeId ?? null);
      if (machine) onCreated(r.value.botId, machine, r.value.threadId);
      else onCreated(r.value.botId);
    } else {
      setError(r.error?.message ? localizeHostError(r.error.message) : t("newBot.createFailed"));
    }
  };
  return (
    <div style={{ position: "fixed", inset: 0, zIndex: 50 }} data-new-bot="" onKeyDown={(e) => { if (isImeComposingEvent(e)) return; if (e.key === "Escape") { if (document.querySelector("[data-model-chip-popup]")) return; dismissDialog(); } }}>
      <P.NewBotBackdrop root={{ "data-backdrop": "", onClick: (e) => { if (e.target === e.currentTarget) dismissDialog(); } }}>
        <div role="dialog" aria-modal="true" aria-label={t("nav.newBot")} style={{ backgroundColor: "var(--goat2-popover, #FFFFFF)", borderRadius: "var(--radius-card)", boxShadow: "var(--goat2-shadow-dialog, #00000029 0px 24px 64px, #0000000A 0px 0px 0px 1px)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, maxHeight: "calc(100vh - 32px)", maxWidth: "calc(100vw - 32px)", overflow: "hidden", width: 640 }}>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", paddingBottom: 4, paddingInline: 24, paddingTop: 20 }}>
            <div style={{ color: INK, fontFamily: FONT, fontSize: 16, fontWeight: 600, lineHeight: "20px" }}>{t("nav.newBot")}</div>
            <div {...btn(t("settings.memory.prompt.close"), dismissDialog)} style={{ alignItems: "center", borderRadius: "calc(var(--radius-control) - 2px)", cursor: "pointer", display: "flex", height: 28, justifyContent: "center", width: 28 }}>
              <span aria-hidden="true" style={{ color: "var(--goat2-faint, #8A8A90)", fontFamily: FONT, fontSize: 18, lineHeight: "22px" }}>×</span>
            </div>
          </div>
          <div data-new-bot-body="" style={{ minHeight: 0, overflowY: "auto", overscrollBehavior: "contain" }}>
            <div style={{ alignItems: "center", display: "flex", gap: 20, paddingBlock: 14, paddingInline: 24 }}>
              <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)", borderRadius: "var(--radius-card)", display: "flex", flexShrink: 0, height: 84, justifyContent: "center", width: 84 }}>
                <V1BotFaceAt shape={face.shape} color={face.color} imageUrl={face.imageUrl} imageCrop={face.imageCrop} main={false} size={64} place="header" state="idle" alwaysAnimate />
              </div>
              <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 6, minWidth: 0 }}>
                <label htmlFor={ids + "name"} style={label}>{t("settings.skillsMcp.dialog.nameLabel")}</label>
                <div style={{ ...box, height: 40 }}>
                  <input id={ids + "name"} autoFocus aria-label={t("settings.skillsMcp.dialog.nameLabel")} value={name} placeholder={t("newBot.namePlaceholder")} onChange={(e) => { setName(e.target.value); setError(null); }} style={input} />
                </div>
              </div>
            </div>
            {picker}
            <div style={{ paddingBottom: 14, paddingInline: 24 }}>
              <BotFacePicker
                face={face}
                isMain={false}
                botName={name}
                disabled={busy}
                onChange={(next) => setFace({ ...next, goat: false })}
                onOpenMediaSettings={() => {
                  leaveForSetup();
                  openMediaStudio();
                }}
              />
            </div>
            <div style={{ borderTop: "1px solid " + BORDER, display: "flex", flexDirection: "column", gap: 12, paddingBlock: 12, paddingInline: 24 }}>
              <button type="button" data-new-bot-more="" aria-expanded={moreOpen} aria-controls={ids + "more"} onClick={() => setMoreOpen((o) => !o)}
                style={{ all: "unset", alignItems: "center", boxSizing: "border-box", cursor: "pointer", display: "flex", gap: 8, minHeight: 28, width: "100%" }}>
                <Chevron open={moreOpen} />
                <span style={{ color: INK, fontFamily: FONT, fontSize: 13, fontWeight: 500, lineHeight: "16px" }}>{t("newBot.moreOptions")}</span>
                <span style={{ color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px", marginLeft: "auto", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {(purpose.trim() ? purpose.trim() + " · " : "") + modelName}
                </span>
              </button>
              {moreOpen ? (
                <div id={ids + "more"} style={{ display: "flex", flexDirection: "column", gap: 16 }}>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <label htmlFor={ids + "purpose"} style={label}>{t("newBot.purpose")}</label>
                    <div style={{ ...box, height: 60 }}>
                      <textarea id={ids + "purpose"} aria-label={t("newBot.purpose")} rows={2} value={purpose} placeholder={t("newBot.purposePlaceholder")} onChange={(e) => setPurpose(e.target.value)} style={{ ...input, resize: "none" }} />
                    </div>
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
                    <div style={label}>{t("welcome.providers.modelLabel")}</div>
                    <ModelChip variant="field" selection={selection} onChange={(next) => { setPickedSelection(next); setError(null); }} label={name.trim() || t("nav.newBot")} locked={null} onOpenProviders={leaveForSetup} />
                  </div>
                </div>
              ) : null}
            </div>
          </div>
          <div style={{ borderTop: "1px solid " + BORDER, display: "flex", flexShrink: 0, gap: 8, justifyContent: "end", paddingBlock: 16, paddingInline: 24 }}>
            {error ? <div role="alert" style={{ alignSelf: "center", color: MUTED, fontFamily: FONT, fontSize: 13, marginRight: "auto", maxHeight: "20dvh", overflowY: "auto", overflowWrap: "anywhere" }}>{error}</div> : null}
            <TextButton el={btn(t("welcome.bot.cancel"), dismissDialog)}>{t("welcome.bot.cancel")}</TextButton>
            <TextButton primary el={{ ...btn(t("newBot.create"), () => void create()), "aria-busy": busy, "aria-disabled": blocked || busy }}>{busy ? t("newBot.creating") : t("newBot.create")}</TextButton>
          </div>
        </div>
      </P.NewBotBackdrop>
    </div>
  );
}
