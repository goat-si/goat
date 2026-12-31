import { useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { SecretMetadataPatch, VaultAgentAccessPolicyKnown } from "@goat2/contracts-rs";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { consumeEscape } from "../../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import type { SecretsCopy } from "./copy.ts";
import { canChangeKind, draftOf, hostsIn, isHostName, isSingleValue, MAX_ALLOWED_HOSTS, metadataPatch, rulesFor } from "./metadataDraft.ts";
import { validateSecretName, type SecretEntry, type SecretsMutationResult } from "./types.ts";
import { VaultDialogFrame } from "./VaultDialogFrame.tsx";
import { holdDialogFocus, isEscapeForAnother } from "./vaultDialogFocus.ts";

export const RULE_LABEL: Readonly<Record<VaultAgentAccessPolicyKnown, WebTranslationKey>> = {
  auto_use: "settings.secrets.rule.autoUse",
  ask_every_time: "settings.secrets.rule.askEveryTime",
  always_ask_once: "settings.secrets.rule.askFirst",
  never_share: "settings.secrets.rule.never",
};

export function ruleLabel(rule: string): WebTranslationKey {
  return Object.hasOwn(RULE_LABEL, rule) ? RULE_LABEL[rule as VaultAgentAccessPolicyKnown] : "settings.secrets.rule.unknown";
}

function Field({ id, label, hint, error, children }: {
  readonly id: string;
  readonly label: string;
  readonly hint?: string | null;
  readonly error?: string | null;
  readonly children: ReactNode;
}) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 5, minWidth: 0 }}>
      <label htmlFor={id} style={text(12, INK, 500)}>{label}</label>
      {children}
      {error || hint ? (
        <div id={id + "-note"} role={error ? "alert" : undefined} style={text(12, error ? "var(--goat2-danger, #D83A3A)" : MUTED)}>{error || hint}</div>
      ) : null}
    </div>
  );
}

/** Changes what the Vault says about an entry. Its value is never part of this form. */
export function SecretEditDialog({ entry, copy, onSave, onClose }: {
  readonly entry: SecretEntry;
  readonly copy: SecretsCopy;
  readonly onSave: (id: string, patch: SecretMetadataPatch) => Promise<SecretsMutationResult<SecretEntry>>;
  readonly onClose: () => void;
}) {
  const webT = useWebT();
  const id = useId();
  const imeForm = useImeSafeFormProps();
  const [draft, setDraft] = useState(() => draftOf(entry));
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [nameError, setNameError] = useState<string | null>(null);
  const [hostsError, setHostsError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const closeRef = useLatestRef(onClose);
  const [attach] = useState(() => (frame: HTMLElement | null) => {
    if (!frame) return;
    const release = holdDialogFocus(frame);
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event) || isEscapeForAnother(event, frame)) return;
      consumeEscape(event);
      if (!savingRef.current) closeRef.current();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      release();
    };
  });

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (savingRef.current) return;
    const badName = validateSecretName(draft.name);
    const hosts = draft.isApiKey ? hostsIn(draft.hosts) : [];
    const badHosts = hosts.length > MAX_ALLOWED_HOSTS || !hosts.every(isHostName);
    setNameError(badName ? copy.nameValidation[badName] : null);
    setHostsError(badHosts ? webT("settings.secrets.hostsError") : null);
    setFormError(null);
    if (badName || badHosts) return;
    const patch = metadataPatch(entry, draft);
    if (Object.keys(patch).length === 0) {
      onClose();
      return;
    }
    savingRef.current = true;
    setSaving(true);
    const result = await onSave(entry.id, patch).catch(() => null);
    savingRef.current = false;
    setSaving(false);
    if (result?.ok) onClose();
    else setFormError(result?.message || webT("settings.secrets.error.updateFailed"));
  };

  const rules = rulesFor(entry);
  const isUnruled = draft.agentAccess === "" && isSingleValue(entry);
  const isListedRule = rules.some((rule) => rule === draft.agentAccess);
  return (
    <VaultDialogFrame frameRef={attach} title={webT("settings.secrets.editTitle", { name: entry.name })} description={webT("settings.secrets.editBody")} closeLabel={copy.closeFormButton} busy={saving} onClose={onClose}>
      <form {...imeForm} onSubmit={(event) => void handleSubmit(event)} noValidate className="goat2-vault-form">
        <div className="goat2-modal-body goat2-vault-fields">
          <Field id={id + "-name"} label={copy.nameLabel} error={nameError}>
            <input id={id + "-name"} name="editName" className="goat2-modal-input" type="text" autoComplete="off" spellCheck={false} value={draft.name} disabled={saving}
              aria-invalid={nameError !== null} aria-describedby={nameError ? id + "-name-note" : undefined}
              onChange={(event) => setDraft({ ...draft, name: event.target.value })} />
          </Field>
          <Field id={id + "-description"} label={copy.descriptionLabel}>
            <input id={id + "-description"} name="editDescription" className="goat2-modal-input" type="text" autoComplete="off" value={draft.description} disabled={saving}
              onChange={(event) => setDraft({ ...draft, description: event.target.value })} />
          </Field>
          {canChangeKind(entry) ? (
            <Field id={id + "-kind"} label={webT("settings.secrets.kindLabel")}>
              <select id={id + "-kind"} name="editKind" className="goat2-modal-select" value={draft.isApiKey ? "api_key" : "secret"} disabled={saving}
                onChange={(event) => setDraft({ ...draft, isApiKey: event.target.value === "api_key" })}>
                <option value="secret">{webT("settings.secrets.kind.secret")}</option>
                <option value="api_key">{webT("settings.secrets.kind.apiKey")}</option>
              </select>
            </Field>
          ) : null}
          {draft.isApiKey ? (
            <Field id={id + "-hosts"} label={webT("settings.secrets.hostsLabel")} hint={webT("settings.secrets.hostsHint")} error={hostsError}>
              <textarea id={id + "-hosts"} name="editHosts" className="goat2-modal-textarea" rows={3} autoComplete="off" spellCheck={false} value={draft.hosts} disabled={saving}
                aria-invalid={hostsError !== null} aria-describedby={id + "-hosts-note"}
                onChange={(event) => setDraft({ ...draft, hosts: event.target.value })} />
            </Field>
          ) : null}
          <Field id={id + "-rule"} label={webT("settings.secrets.ruleLabel")} hint={isUnruled ? webT("settings.secrets.ruleHint") : null}>
            <select id={id + "-rule"} name="editRule" className="goat2-modal-select" value={draft.agentAccess} disabled={saving}
              aria-describedby={isUnruled ? id + "-rule-note" : undefined}
              onChange={(event) => setDraft({ ...draft, agentAccess: event.target.value })}>
              {isListedRule ? null : (
                <option value={draft.agentAccess}>{webT(draft.agentAccess === "" ? "settings.secrets.rule.none" : ruleLabel(draft.agentAccess))}</option>
              )}
              {rules.map((rule) => <option key={rule} value={rule}>{webT(RULE_LABEL[rule])}</option>)}
            </select>
          </Field>
          {formError ? <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}><HostErrorText message={formError} /></div> : null}
        </div>
        <div className="goat2-modal-footer">
          <button type="button" className="goat2-modal-btn" disabled={saving} onClick={onClose}>{copy.cancelButton}</button>
          <button type="submit" className="goat2-modal-btn" data-variant="primary" disabled={saving}>
            {saving ? copy.savingSecretButton : webT("settings.secrets.saveChangesButton")}
          </button>
        </div>
      </form>
    </VaultDialogFrame>
  );
}
