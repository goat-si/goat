import type { CSSProperties } from "react";
import { CardPreview } from "../../CardPreview.tsx";
import { useWebT, type WebLocale, type WebTranslationKey } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { MONO_TEXT } from "../projects/styles.tsx";
import { getScopeLabel, type SecretsCopy } from "./copy.ts";
import { SecretCode } from "./SecretCode.tsx";
import { ruleLabel } from "./SecretEditDialog.tsx";
import { formatSecretTimestamp, type SecretEntry } from "./types.ts";

const TABULAR_META: CSSProperties = {
  ...text(12, MUTED),
  fontVariantNumeric: "tabular-nums",
};

const KIND_LABEL: Readonly<Record<string, WebTranslationKey>> = {
  login: "settings.secrets.kind.login",
  payment_card: "settings.secrets.kind.card",
  api_key: "settings.secrets.kind.apiKey",
  totp_only: "settings.secrets.kind.totp",
};

/** The name of an entry, what it is and what the person wrote about it. */
export function SecretTitle({ entry, copy }: { readonly entry: SecretEntry; readonly copy: SecretsCopy }) {
  const webT = useWebT();
  const kindLabel = KIND_LABEL[entry.itemKind ?? ""];
  const sourceLabel = entry.providerHint
    ? `${copy.sources[entry.source]} · ${entry.providerHint}`
    : copy.sources[entry.source];

  return (
    <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 4 }}>
      <div style={{ display: "flex", alignItems: "baseline", gap: 8, flexWrap: "wrap" }}>
        <span style={{ ...text(14, INK, 600), ...MONO_TEXT, overflowWrap: "anywhere" }}>{entry.name}</span>
        <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap", ...text(12, MUTED) }}>
          {kindLabel ? (
            <>
              <span style={{ color: INK, fontWeight: 500 }}>{webT(kindLabel)}</span>
              <span aria-hidden="true" style={{ color: FAINT }}>·</span>
            </>
          ) : null}
          <span style={{ color: INK, fontWeight: 500 }}>{getScopeLabel(copy, entry.scope)}</span>
          <span aria-hidden="true" style={{ color: FAINT }}>·</span>
          <span>{sourceLabel}</span>
          {entry.projectTitle ? (
            <>
              <span aria-hidden="true" style={{ color: FAINT }}>·</span>
              <span>{entry.projectTitle}</span>
            </>
          ) : null}
        </span>
      </div>

      {entry.description ? (
        <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}><CardPreview text={entry.description} /></p>
      ) : null}
    </div>
  );
}

/** Where an entry may be used, when it changed and what agents may do with it. `isHere`: the Vault is the one of the connected host. */
export function SecretDetails({ entry, copy, locale, isHere }: {
  readonly entry: SecretEntry;
  readonly copy: SecretsCopy;
  readonly locale: WebLocale;
  readonly isHere: boolean;
}) {
  const webT = useWebT();
  return (
    <>
      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          gap: "4px 16px",
          ...TABULAR_META,
        }}
      >
        <span style={{ display: "inline-flex", alignItems: "center", gap: 4, minWidth: 0 }}>
          <span style={text(12, FAINT, 500)}>{copy.domainMetaLabel}:</span>
          <span style={{ ...text(12, entry.domain ? INK : MUTED), ...MONO_TEXT, overflowWrap: "anywhere" }}>
            {[entry.domain, ...(entry.allowedHosts ?? [])].filter(Boolean).join(", ") || webT("settings.secrets.noDomain")}
          </span>
        </span>
        <span>
          <span style={text(12, FAINT, 500)}>{copy.createdLabel}: </span>
          {formatSecretTimestamp(entry.createdAt, locale)}
        </span>
        <span>
          <span style={text(12, FAINT, 500)}>{copy.rotatedLabel}: </span>
          {entry.rotatedAt
            ? formatSecretTimestamp(entry.rotatedAt, locale)
            : copy.notRotatedLabel}
        </span>
        {entry.agentAccess ? (
          <span>
            <span style={text(12, FAINT, 500)}>{webT("settings.secrets.ruleLabel")}: </span>
            {webT(ruleLabel(entry.agentAccess))}
          </span>
        ) : null}
      </div>
      {entry.hasTotp && isHere ? <SecretCode id={entry.id} /> : null}
    </>
  );
}
