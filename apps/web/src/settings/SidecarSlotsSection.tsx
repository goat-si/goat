// Settings > Channels sidecar slots. Shown only when the host serves them. The bearer token is a write-only
// password field: it is sent on save and cleared, and it is never written back into the page.
import { useState, type CSSProperties, type FormEvent, type ReactNode } from "react";
import {
  redactBotChannelSecrets,
  type SidecarSlotInput,
  type SidecarSlotView,
} from "@goat2/client/bot-channels";
import type { RuntimeMode as ContractRuntimeMode } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { text, Toggle } from "../providers/ui.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import type { BotChannelHostPort } from "./botChannelHostAdapter.ts";
import { SIDECAR_SLOT_ID_RE, isLoopbackSidecarBaseUrl } from "./sidecarSlotRules.ts";
import { SidecarSlotSummaryRow } from "./SidecarSlotSummaryRow.tsx";
import { CARD_SURFACE } from "../cardSurface.ts";

type Mode = ContractRuntimeMode;

const RUNTIME_MODES = ["approval-required", "auto-accept-edits", "auto", "full-access"] as const;

interface Draft {
  slotId: string;
  displayName: string;
  baseUrl: string;
  token: string;
  senders: string;
  openDm: boolean;
  allowAttachments: boolean;
  runtimeMode: Mode;
  enabled: boolean;
}

type Editor = { mode: "closed" } | { mode: "new" } | { mode: "edit"; slotId: string };
type PendingConfirm = { slotId: string; action: "stop" | "remove" } | null;

const SECTION_CSS = "[data-channels-section='sidecars'] :is(button, input, select):focus-visible { outline: 2px solid var(--goat2-focus-ring); outline-offset: 2px; }";

const fieldStyle: CSSProperties = {
  background: "var(--surface-well)",
  border: "1px solid var(--border-strong)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  boxSizing: "border-box",
  color: "var(--fg-primary)",
  fontFamily: "inherit",
  fontSize: 13,
  lineHeight: "18px",
  minHeight: 36,
  padding: "8px 10px",
  width: "100%",
};

const secondaryBtn: CSSProperties = {
  background: "var(--surface-well)",
  border: "1px solid var(--border-strong)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  color: "var(--fg-primary)",
  cursor: "pointer",
  padding: "6px 12px",
  ...text(12, "var(--fg-primary)", 500),
};

const primaryBtn: CSSProperties = {
  background: "var(--fg-primary)",
  border: "1px solid transparent",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  color: "var(--fg-on-primary)",
  cursor: "pointer",
  padding: "7px 14px",
  ...text(13, "var(--fg-on-primary)", 500),
};

function emptyDraft(): Draft {
  return {
    slotId: "",
    displayName: "",
    baseUrl: "",
    token: "",
    senders: "",
    openDm: false,
    allowAttachments: false,
    runtimeMode: "approval-required",
    enabled: true,
  };
}

function draftFrom(slot: SidecarSlotView): Draft {
  return {
    slotId: slot.settings.slotId,
    displayName: slot.settings.displayName,
    baseUrl: slot.settings.baseUrl,
    token: "",
    senders: slot.settings.allowedSenderIds.join(", "),
    openDm: slot.settings.openDm,
    allowAttachments: slot.settings.allowAttachments,
    runtimeMode: slot.settings.effectiveRuntimeMode,
    enabled: slot.settings.enabled,
  };
}

function parseSenders(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(",")) {
    const id = part.trim();
    if (id.length === 0 || seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  return out;
}

function redactShown(message: string, secret: string): string {
  const next = redactBotChannelSecrets(message);
  const lowered = next.toLowerCase();
  const marker = "bearer ";
  const parts: string[] = [];
  let cursor = 0;
  for (;;) {
    const at = lowered.indexOf(marker, cursor);
    if (at < 0) {
      parts.push(next.slice(cursor));
      break;
    }
    parts.push(next.slice(cursor, at), "Bearer [redacted]");
    let end = at + marker.length;
    while (end < next.length && next[end] !== " ") end += 1;
    cursor = end;
  }
  const rebuilt = parts.join("");
  return secret.length > 0 ? rebuilt.split(secret).join("[redacted]") : rebuilt;
}

function runtimeChoiceLabel(mode: string, t: ReturnType<typeof useWebT>): string {
  if (mode === "approval-required") return t("settings.channels.sidecars.runtimeMode.approval-required");
  if (mode === "auto-accept-edits") return t("settings.channels.sidecars.runtimeMode.auto-accept-edits");
  if (mode === "auto") return t("settings.channels.sidecars.runtimeMode.auto");
  if (mode === "full-access") return t("settings.channels.sidecars.runtimeMode.full-access");
  return mode;
}

function asRuntimeMode(value: string, current: Mode): Mode {
  if (value === "approval-required" || value === "auto-accept-edits" || value === "auto" || value === "full-access") return value;
  if (value === current) return current;
  return "approval-required";
}

function FieldLabel({ id, label, children }: { readonly id: string; readonly label: string; readonly children: ReactNode }) {
  return (
    <label htmlFor={id} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      <span style={text(12, "var(--fg-secondary)", 600)}>{label}</span>
      {children}
    </label>
  );
}

export function SidecarSlotsSection({
  slots,
  errorMessage,
  port,
  onUpsert,
  onRemove,
}: {
  readonly slots: readonly SidecarSlotView[];
  readonly errorMessage?: string | undefined;
  readonly port: BotChannelHostPort;
  readonly onUpsert: (slot: SidecarSlotView) => void;
  readonly onRemove: (slotId: string) => void;
} ) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const [editor, setEditor] = useState<Editor>({ mode: "closed" });
  const [draft, setDraft] = useState<Draft>(emptyDraft);
  const [formError, setFormError] = useState<string | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<PendingConfirm>(null);

  const openNew = () => {
    setEditor({ mode: "new" });
    setDraft(emptyDraft());
    setFormError(undefined);
    setConfirm(null);
  };
  const openEdit = (slot: SidecarSlotView) => {
    setEditor({ mode: "edit", slotId: slot.settings.slotId });
    setDraft(draftFrom(slot));
    setFormError(undefined);
    setConfirm(null);
  };
  const closeEditor = () => {
    setDraft((current) => ({ ...current, token: "" }));
    setEditor({ mode: "closed" });
    setFormError(undefined);
  };

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy || editor.mode === "closed") return;
    const slotId = draft.slotId.trim();
    const displayName = draft.displayName.trim();
    const baseUrl = draft.baseUrl.trim();
    const token = draft.token.trim();
    if (!SIDECAR_SLOT_ID_RE.test(slotId)) {
      setFormError(t("settings.channels.sidecars.error.slotId"));
      return;
    }
    if (displayName.length === 0) {
      setFormError(t("settings.channels.sidecars.error.displayName"));
      return;
    }
    if (!isLoopbackSidecarBaseUrl(baseUrl)) {
      setFormError(t("settings.channels.sidecars.error.baseUrl"));
      return;
    }
    if (editor.mode === "new" && token.length === 0) {
      setFormError(t("settings.channels.sidecars.error.tokenRequired"));
      return;
    }
    const input: SidecarSlotInput = {
      slotId,
      displayName,
      baseUrl,
      enabled: draft.enabled,
      effectiveRuntimeMode: draft.runtimeMode,
      allowedSenderIds: parseSenders(draft.senders),
      openDm: draft.openDm,
      allowAttachments: draft.allowAttachments,
      ...(token.length > 0 ? { bearerToken: token } : {}),
    };
    setBusy(true);
    setFormError(undefined);
    void port.upsertSidecarSlot(input).then(
      (slot) => {
        onUpsert(slot);
        setDraft((current) => ({ ...current, token: "" }));
        setEditor({ mode: "closed" });
        setBusy(false);
      },
      (caught: unknown) => {
        const raw = caught instanceof Error ? caught.message : t("settings.channels.sidecars.error.generic");
        setFormError(redactShown(raw, token));
        setDraft((current) => ({ ...current, token: "" }));
        setBusy(false);
      },
    );
  };

  const fail = (caught: unknown) => {
    const raw = caught instanceof Error ? caught.message : t("settings.channels.sidecars.error.generic");
    setFormError(redactShown(raw, ""));
    setBusy(false);
  };
  const reconnect = (slotId: string) => {
    setBusy(true);
    setFormError(undefined);
    void port.reconnectSidecarSlot(slotId).then((slot) => {
      onUpsert(slot);
      setBusy(false);
    }, fail);
  };
  const stopAndRestart = (slotId: string) => {
    setBusy(true);
    setFormError(undefined);
    void port.stopAndRestartSidecarSlot(slotId).then((slot) => {
      onUpsert(slot);
      setConfirm(null);
      setBusy(false);
    }, fail);
  };
  const remove = (slotId: string) => {
    setBusy(true);
    setFormError(undefined);
    void port.removeSidecarSlot(slotId).then((result) => {
      onRemove(result.connectionId);
      setConfirm(null);
      if (editor.mode === "edit" && editor.slotId === slotId) closeEditor();
      setBusy(false);
    }, fail);
  };

  const knownMode = RUNTIME_MODES.some((mode) => mode === draft.runtimeMode);
  const editing = editor.mode !== "closed";

  return (
    <section data-channels-section="sidecars" aria-label={t("settings.channels.sidecars.title")} style={{ display: "flex", flexDirection: "column", gap: 12, minWidth: 0, width: "100%" }}>
      <style>{SECTION_CSS}</style>
      <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <rect x="3" y="3" width="7" height="7" rx="1.5" />
            <rect x="14" y="14" width="7" height="7" rx="1.5" />
            <path d="M10 6.5h4.5a3 3 0 0 1 3 3V14" />
          </svg>
          <h3 style={{ ...text(14, "var(--fg-primary)", 600), margin: 0 }}>{t("settings.channels.sidecars.title")}</h3>
        </div>
        <p style={{ ...text(12, "var(--fg-secondary)"), margin: 0 }}>{t("settings.channels.sidecars.subtitle")}</p>
      </header>
      {errorMessage ? <p role="alert" data-sidecar-load-error style={{ ...text(12, "var(--signal-danger)"), margin: 0 }}>{errorMessage}</p> : null}
      {formError ? <p role="alert" data-sidecar-form-error style={{ ...text(12, "var(--signal-danger)"), margin: 0 }}>{formError}</p> : null}
      {editing ? (
        <form {...imeForm} data-sidecar-form="" onSubmit={submit} style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <FieldLabel id="sidecar-slot-id" label={t("settings.channels.sidecars.slotId")} >
            <input id="sidecar-slot-id" data-sidecar-field="slot-id" value={draft.slotId} disabled={busy || editor.mode === "edit"} autoComplete="off" spellCheck={false} style={fieldStyle} onChange={(event) => setDraft((current) => ({ ...current, slotId: event.target.value }))} />
          </FieldLabel>
          <FieldLabel id="sidecar-display-name" label={t("settings.channels.sidecars.displayName")} >
            <input id="sidecar-display-name" data-sidecar-field="display-name" value={draft.displayName} disabled={busy} autoComplete="off" style={fieldStyle} onChange={(event) => setDraft((current) => ({ ...current, displayName: event.target.value }))} />
          </FieldLabel>
          <FieldLabel id="sidecar-base-url" label={t("settings.channels.sidecars.baseUrl")} >
            <input id="sidecar-base-url" data-sidecar-field="base-url" value={draft.baseUrl} disabled={busy} autoComplete="off" spellCheck={false} placeholder={t("settings.channels.sidecars.baseUrlPlaceholder")} style={fieldStyle} onChange={(event) => setDraft((current) => ({ ...current, baseUrl: event.target.value }))} />
          </FieldLabel>
          <FieldLabel id="sidecar-bearer-token" label={t("settings.channels.sidecars.bearerToken")} >
            <input id="sidecar-bearer-token" data-sidecar-field="bearer-token" type="password" value={draft.token} disabled={busy} autoComplete="new-password" spellCheck={false} placeholder={editor.mode === "edit" ? t("settings.channels.sidecars.bearerTokenHintSaved") : t("settings.channels.sidecars.bearerTokenHintNew")} style={fieldStyle} onChange={(event) => setDraft((current) => ({ ...current, token: event.target.value }))} />
          </FieldLabel>
          <p style={{ ...text(12, "var(--fg-faint)"), margin: 0 }}>{editor.mode === "edit" ? t("settings.channels.sidecars.bearerTokenHintSaved") : t("settings.channels.sidecars.bearerTokenHintNew")}</p>
          <FieldLabel id="sidecar-senders" label={t("settings.channels.sidecars.allowedSenders")} >
            <input id="sidecar-senders" data-sidecar-field="allowed-senders" value={draft.senders} disabled={busy} autoComplete="off" placeholder={t("settings.channels.sidecars.allowedSendersHint")} style={fieldStyle} onChange={(event) => setDraft((current) => ({ ...current, senders: event.target.value }))} />
          </FieldLabel>
          <p style={{ ...text(12, "var(--fg-faint)"), margin: 0 }}>{t("settings.channels.sidecars.allowedSendersHint")}</p>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <span style={text(13, "var(--fg-primary)", 500)}>{t("settings.channels.sidecars.openDm")}</span>
            <span data-sidecar-field="open-dm">
              <Toggle on={draft.openDm} disabled={busy} label={t("settings.channels.sidecars.openDm")} onChange={(on) => setDraft((current) => ({ ...current, openDm: on }))} />
            </span>
          </div>
          {draft.openDm && parseSenders(draft.senders).length === 0 ? <p data-sidecar-open-dm-warning role="alert" style={{ ...text(12, "var(--signal-danger)", 600), margin: 0 }}>{t("settings.channels.sidecars.openDmWarning")}</p> : null}
          {draft.openDm && parseSenders(draft.senders).length > 0 ? <p data-sidecar-open-dm-limited style={{ ...text(12, "var(--fg-secondary)"), margin: 0 }}>{t("settings.channels.sidecars.openDmLimited")}</p> : null}
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <span style={text(13, "var(--fg-primary)", 500)}>{t("settings.channels.sidecars.allowAttachments")}</span>
            <span data-sidecar-field="allow-attachments">
              <Toggle on={draft.allowAttachments} disabled={busy} label={t("settings.channels.sidecars.allowAttachments")} onChange={(on) => setDraft((current) => ({ ...current, allowAttachments: on }))} />
            </span>
          </div>
          <FieldLabel id="sidecar-runtime-mode" label={t("settings.channels.sidecars.runtimeMode")} >
            <select id="sidecar-runtime-mode" data-sidecar-field="runtime-mode" value={draft.runtimeMode} disabled={busy} style={fieldStyle} onChange={(event) => setDraft((current) => ({ ...current, runtimeMode: asRuntimeMode(event.target.value, current.runtimeMode) }))}>
              {knownMode ? null : <option value={draft.runtimeMode}>{runtimeChoiceLabel(draft.runtimeMode, t)}</option>}
              {RUNTIME_MODES.map((mode) => <option key={mode} value={mode}>{runtimeChoiceLabel(mode, t)}</option>)}
            </select>
          </FieldLabel>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
            <button type="submit" data-sidecar-action="save" disabled={busy} style={{ ...primaryBtn, opacity: busy ? 0.55 : 1 }}>{t("settings.channels.sidecars.save")}</button>
            <button type="button" data-sidecar-action="cancel" disabled={busy} onClick={closeEditor} style={secondaryBtn}>{t("settings.channels.sidecars.cancel")}</button>
          </div>
        </form>
      ) : (
        <button type="button" data-sidecar-action="add" onClick={openNew} style={{ ...secondaryBtn, alignSelf: "flex-start" }}>{t("settings.channels.sidecars.add")}</button>
      )}
      {slots.length === 0 ? <p data-sidecar-empty style={{ ...text(12, "var(--fg-faint)"), margin: 0 }}>{t("settings.channels.sidecars.empty")}</p> : null}
      {slots.map((slot) => {
        const slotId = slot.settings.slotId;
        const pending = confirm !== null && confirm.slotId === slotId ? confirm.action : null;
        return (
          <article key={slotId} data-sidecar-slot={slotId} style={{ ...CARD_SURFACE, display: "flex", flexDirection: "column", gap: 10, padding: "14px 16px" }}>
            <SidecarSlotSummaryRow slot={slot} />
            {pending === "stop" ? <p data-sidecar-confirm-copy="stop-restart" style={{ ...text(12, "var(--signal-warning)"), margin: 0 }}>{t("settings.channels.sidecars.stopRestartConfirm")}</p> : null}
            {pending === "remove" ? <p data-sidecar-confirm-copy="remove" style={{ ...text(12, "var(--signal-danger)"), margin: 0 }}>{t("settings.channels.sidecars.removeConfirm")}</p> : null}
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <button type="button" data-sidecar-action="edit" disabled={busy} aria-label={t("settings.channels.sidecars.editNamed", { name: slot.settings.displayName })} onClick={() => openEdit(slot)} style={secondaryBtn}>{t("settings.channels.sidecars.edit")}</button>
              <button type="button" data-sidecar-action="reconnect" disabled={busy} aria-label={t("settings.channels.sidecars.reconnectNamed", { name: slot.settings.displayName })} onClick={() => reconnect(slotId)} style={secondaryBtn}>{t("settings.channels.sidecars.reconnect")}</button>
              {pending === "stop" ? (
                <button type="button" data-sidecar-confirm="stop-restart" disabled={busy} onClick={() => stopAndRestart(slotId)} style={primaryBtn}>{t("settings.channels.sidecars.stopRestartConfirmAction")}</button>
              ) : (
                <button type="button" data-sidecar-action="stop-restart" disabled={busy} aria-label={t("settings.channels.sidecars.stopRestartNamed", { name: slot.settings.displayName })} onClick={() => setConfirm({ slotId, action: "stop" })} style={secondaryBtn}>{t("settings.channels.sidecars.stopRestart")}</button>
              )}
              {pending === "remove" ? (
                <button type="button" data-sidecar-confirm="remove" disabled={busy} onClick={() => remove(slotId)} style={primaryBtn}>{t("settings.channels.sidecars.removeConfirmAction")}</button>
              ) : (
                <button type="button" data-sidecar-action="remove" disabled={busy} aria-label={t("settings.channels.sidecars.removeNamed", { name: slot.settings.displayName })} onClick={() => setConfirm({ slotId, action: "remove" })} style={secondaryBtn}>{t("settings.channels.sidecars.remove")}</button>
              )}
              {pending !== null ? (
                <button type="button" data-sidecar-confirm-cancel="" disabled={busy} onClick={() => setConfirm(null)} style={secondaryBtn}>{t("settings.channels.sidecars.cancel")}</button>
              ) : null}
            </div>
          </article>
        );
      })}
    </section>
  );
}
