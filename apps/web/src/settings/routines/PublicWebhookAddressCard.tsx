// Routines > Defaults > Public webhook address: the https address senders on the internet use to reach this machine
// (HostSettings.publicWebhookBaseUrl, person-only). It is display only: routine rows build their webhook URLs from it.
import { useId, useState } from "react";
import type { HostSettings } from "@goat2/contracts-rs";
import { parsePublicWebhookBaseUrl } from "@goat2/client/runtime/webhookAddress";
import { useHostSettingsFeed } from "../../hostSettingsFeed.ts";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import {
  CARD_STYLE,
  CardHeader,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  disabledStyle,
} from "../projects/styles.tsx";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "../scopedHostSettings.ts";
import { publicWebhookPreview } from "./publicWebhookBase.ts";

const DANGER_TEXT = "var(--goat2-danger-text, var(--goat2-danger, #B42318))";

export interface PublicWebhookAddressFormProps {
  readonly saved: string;
  readonly status: "loading" | "live" | "unavailable";
  readonly unavailableReason: string | null;
  readonly savePatch: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
  readonly onSaved: (next: string) => void;
}

type Pending = "save" | "clear";

export function PublicWebhookAddressForm({
  saved,
  status,
  unavailableReason,
  savePatch,
  onSaved,
}: PublicWebhookAddressFormProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const id = useId();
  const [draft, setDraft] = useState<string | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const value = draft ?? saved;
  const entered = value.trim();
  const disabled = status !== "live" || pending !== null;
  const canSave = !disabled && entered !== "" && entered !== saved;
  // While the entry is not usable, the address in effect is still the saved one.
  const preview = publicWebhookPreview(entered) ?? publicWebhookPreview(saved);

  const send = (kind: Pending, next: string) => {
    setPending(kind);
    setError(null);
    setNotice(null);
    const fail = (message: string | undefined) => {
      setPending(null);
      setError(message || t("settings.routines.publicAddress.saveFailed"));
    };
    void savePatch({ publicWebhookBaseUrl: next })
      .then((outcome) => {
        if (!outcome.ok) return fail(outcome.error);
        onSaved(next);
        setDraft(null);
        setPending(null);
        setNotice(
          t(kind === "clear" ? "settings.routines.publicAddress.cleared" : "settings.routines.publicAddress.saved"),
        );
      })
      .catch((cause: unknown) => fail(cause instanceof Error ? cause.message : undefined));
  };

  const submit = () => {
    if (!canSave) return;
    if (parsePublicWebhookBaseUrl(entered) === null) {
      setNotice(null);
      setError(t("settings.routines.publicAddress.invalid"));
      return;
    }
    send("save", entered);
  };

  const hint =
    status === "loading"
      ? t("settings.routines.publicAddress.loading")
      : status === "unavailable"
        ? unavailableReason ?? t("settings.routines.publicAddress.unavailable")
        : t("settings.routines.publicAddress.hint");

  return (
    <section
      aria-label={t("settings.routines.publicAddress.title")}
      data-public-webhook-address={status}
      style={CARD_STYLE}
    >
      <CardHeader
        title={t("settings.routines.publicAddress.title")}
        description={t("settings.routines.publicAddress.description")}
      />
      <form
        {...imeForm}
        noValidate
        aria-busy={pending !== null}
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
        style={{ display: "flex", flexDirection: "column", gap: 6 }}
      >
        <label htmlFor={id} style={text(12, INK, 500)}>
          {t("settings.routines.publicAddress.label")}
        </label>
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <input
            id={id}
            type="url"
            inputMode="url"
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            value={value}
            disabled={disabled}
            placeholder={t("settings.routines.publicAddress.placeholder")}
            aria-invalid={error !== null}
            aria-describedby={id + "-hint"}
            onChange={(event) => {
              setDraft(event.target.value);
              setError(null);
              setNotice(null);
            }}
            style={{ ...INPUT_STYLE, flex: "1 1 240px", minWidth: 0, ...disabledStyle(disabled) }}
          />
          <button
            type="submit"
            data-routine-btn="primary"
            disabled={!canSave}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(!canSave) }}
          >
            {pending === "save"
              ? t("settings.routines.publicAddress.saving")
              : t("settings.routines.publicAddress.save")}
          </button>
          {saved !== "" ? (
            <button
              type="button"
              data-routine-btn="secondary"
              disabled={disabled}
              onClick={() => send("clear", "")}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(disabled) }}
            >
              {pending === "clear"
                ? t("settings.routines.publicAddress.clearing")
                : t("settings.routines.publicAddress.clear")}
            </button>
          ) : null}
        </div>
        <div id={id + "-hint"} style={{ minHeight: 18 }}>
          {error !== null ? (
            <p role="alert" style={{ ...text(12, DANGER_TEXT), margin: 0 }}>
              <HostErrorText message={error} />
            </p>
          ) : (
            <p role="status" style={{ ...text(12, notice === null ? FAINT : MUTED), margin: 0 }}>
              {notice ?? hint}
            </p>
          )}
        </div>
      </form>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <span style={text(12, INK, 500)}>{t("settings.routines.publicAddress.previewLabel")}</span>
        <span data-public-webhook-preview="" style={{ ...text(12, MUTED), ...(preview ? MONO_TEXT : {}) }}>
          {preview ?? t("settings.routines.publicAddress.previewUnset")}
        </span>
      </div>
    </section>
  );
}

/** The card on this machine's live settings. Routines are listed from this machine, so its address is the one edited. */
export function PublicWebhookAddressCard() {
  const feed = useHostSettingsFeed({ localOnly: true });
  const onSaved = (next: string) =>
    feed.setLiveSettings((current) => {
      if (current === null) return current;
      const { publicWebhookBaseUrl: _previous, ...rest } = current;
      const updated: HostSettings = next === "" ? rest : { ...rest, publicWebhookBaseUrl: next };
      return updated;
    });
  return (
    <PublicWebhookAddressForm
      saved={feed.liveSettings?.publicWebhookBaseUrl ?? ""}
      status={feed.liveSettings === null && feed.status === "live" ? "loading" : feed.status}
      unavailableReason={feed.unavailableReason}
      savePatch={feed.savePatch}
      onSaved={onSaved}
    />
  );
}
