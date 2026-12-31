// Settings > Providers > Aside > Details: Remote Control token, API URL, optional CLI overrides, and sharing the active thread.
import "../i18n/groups/providers.ts";
import { useId, useState, type ReactNode } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { AsideDiagnosticsPanel, useAsideMachineId } from "./AsideDiagnosticsPanel.tsx";
import { AsideKeyRows } from "./AsideGoatToolsSection.tsx";
import { invalidateAsideDiagnostics, useAsideGoatTools } from "./asideDiagnosticsStore.ts";
import { Button, ErrorLine, FAINT, Row, Toggle, text } from "./ui.tsx";

const MIN_ASIDE_API_TOKEN_LENGTH = 6;

type OverrideKey = "asideAccount" | "asideProfile" | "asideHost";

const TEXT_OVERRIDES: ReadonlyArray<readonly [OverrideKey, WebTranslationKey, string]> = [
  ["asideAccount", "providers.aside.account", "ASIDE_ACCOUNT"],
  ["asideProfile", "providers.aside.profile", "ASIDE_PROFILE"],
  ["asideHost", "providers.aside.host", "ASIDE_HOST"],
];

export interface AsideDetailsFieldsProps {
  readonly instanceId: string;
  readonly config: readonly string[];
  readonly sharesActiveThread: boolean;
  readonly busy: boolean;
  readonly patch: (key: string, body: { config?: Record<string, string | null> }) => Promise<boolean>;
  readonly field: (
    label: string,
    value: string,
    set: (v: string) => void,
    placeholder: string,
    secret?: boolean,
    problemId?: string,
  ) => ReactNode;
  readonly validateUrl: (raw: string) => string | null;
}

export function AsideDetailsFields({ instanceId, config, sharesActiveThread, busy, patch, field, validateUrl }: AsideDetailsFieldsProps) {
  const tr = useWebT();
  const [apiToken, setApiToken] = useState("");
  const [apiTokenError, setApiTokenError] = useState<string | null>(null);
  const [apiUrl, setApiUrl] = useState("");
  const [apiUrlError, setApiUrlError] = useState<string | null>(null);
  const [overrides, setOverrides] = useState<Record<OverrideKey, string>>({
    asideAccount: "",
    asideProfile: "",
    asideHost: "",
  });
  const [draftInstanceId, setDraftInstanceId] = useState(instanceId);
  if (draftInstanceId !== instanceId) {
    setDraftInstanceId(instanceId);
    setApiToken("");
    setApiTokenError(null);
    setApiUrl("");
    setApiUrlError(null);
    setOverrides({ asideAccount: "", asideProfile: "", asideHost: "" });
  }

  const goatTools = useAsideGoatTools(instanceId, useAsideMachineId(), [...config].sort().join(","));
  const tokenErrorId = useId();
  const urlErrorId = useId();
  const hasToken = config.includes("apiToken");
  const hasApiUrl = config.includes("apiUrl");
  const configuredLabel = tr("providers.details.configured");
  const setLabel = tr("providers.action.set");
  const clearLabel = tr("providers.action.clear");

  const savePatch = async (
    key: string,
    body: { config?: Record<string, string | null> },
  ): Promise<boolean> => {
    const ok = await patch(key, body);
    if (ok) invalidateAsideDiagnostics(instanceId);
    return ok;
  };

  const saveToken = () => {
    const trimmed = apiToken.trim();
    if (trimmed.length < MIN_ASIDE_API_TOKEN_LENGTH) {
      setApiTokenError(tr("providers.aside.apiTokenShort"));
      return;
    }
    setApiTokenError(null);
    setApiToken("");
    void savePatch("aside-api-token", { config: { apiToken: trimmed } });
  };

  const saveApiUrl = () => {
    const trimmed = apiUrl.trim();
    const validationError = validateUrl(trimmed);
    if (validationError) {
      setApiUrlError(validationError);
      return;
    }
    setApiUrlError(null);
    void savePatch("aside-api-url", { config: { apiUrl: trimmed } }).then((ok) => {
      if (ok) setApiUrl("");
    });
  };

  return (
    <>
      <Row
        label={tr("providers.aside.apiToken")}
        actions={hasToken
          ? <Button onClick={() => { setApiTokenError(null); void savePatch("aside-api-token-clear", { config: { apiToken: null } }); }} disabled={busy}>{clearLabel}</Button>
          : <Button onClick={saveToken} disabled={busy || !apiToken.trim()}>{setLabel}</Button>}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          {hasToken
            ? <span>{configuredLabel}</span>
            : field(
                tr("providers.aside.apiToken"),
                apiToken,
                (value) => {
                  setApiToken(value);
                  if (apiTokenError && (!value.trim() || value.trim().length >= MIN_ASIDE_API_TOKEN_LENGTH)) {
                    setApiTokenError(null);
                  }
                },
                "ASIDE_API_TOKEN",
                true,
                apiTokenError ? tokenErrorId : undefined,
              )}
          <span style={text(12, FAINT)}>{tr("providers.aside.apiTokenHint")}</span>
          {apiTokenError ? <div id={tokenErrorId}><ErrorLine error={apiTokenError} /></div> : null}
        </div>
      </Row>

      <Row
        label={tr("providers.aside.apiUrl")}
        actions={hasApiUrl
          ? <Button onClick={() => { setApiUrlError(null); void savePatch("aside-api-url-clear", { config: { apiUrl: null } }); }} disabled={busy}>{clearLabel}</Button>
          : <Button onClick={saveApiUrl} disabled={busy || !apiUrl.trim()}>{setLabel}</Button>}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          {hasApiUrl
            ? <span>{configuredLabel}</span>
            : field(
                tr("providers.aside.apiUrl"),
                apiUrl,
                (value) => {
                  setApiUrl(value);
                  setApiUrlError(value.trim() ? validateUrl(value) : null);
                },
                "https://api.aside.com",
                false,
                apiUrlError ? urlErrorId : undefined,
              )}
          <span style={text(12, FAINT)}>{tr("providers.aside.apiUrlHint")}</span>
          {apiUrlError ? <div id={urlErrorId}><ErrorLine error={apiUrlError} /></div> : null}
        </div>
      </Row>

      {TEXT_OVERRIDES.map(([key, labelKey, placeholder]) => {
        const configured = config.includes(key);
        const label = tr(labelKey);
        const value = overrides[key];
        return (
          <Row
            key={key}
            label={label}
            actions={configured
              ? <Button onClick={() => void savePatch(`aside-${key}-clear`, { config: { [key]: null } })} disabled={busy}>{clearLabel}</Button>
              : (
                  <Button
                    onClick={() =>
                      void savePatch(`aside-${key}`, { config: { [key]: value.trim() } }).then((ok) => {
                        if (ok) setOverrides((prev) => ({ ...prev, [key]: "" }));
                      })
                    }
                    disabled={busy || !value.trim()}
                  >
                    {setLabel}
                  </Button>
                )}
          >
            {configured
              ? configuredLabel
              : field(label, value, (next) => setOverrides((prev) => ({ ...prev, [key]: next })), placeholder)}
          </Row>
        );
      })}

      {goatTools.state === "connected" ? (
        <Row label={tr("providers.aside.goatTools")}>
          <span style={text(12, FAINT)}>{tr("providers.aside.goatTools.connected")}</span>
        </Row>
      ) : null}

      {goatTools.state === "key_used" ? null : <AsideKeyRows instanceId={instanceId} config={config} />}

      <Row
        label={tr("providers.aside.shareThread")}
        actions={(
          <Toggle
            on={sharesActiveThread}
            label={tr("providers.aside.shareThread")}
            disabled={busy}
            onChange={(on) => void patch("aside-share-thread", { config: { shareActiveThreadMcp: on ? "true" : "false" } })}
          />
        )}
      >
        <span style={text(12, FAINT)}>{tr("providers.aside.shareThreadHint")}</span>
      </Row>

      <AsideDiagnosticsPanel
        instanceId={instanceId}
        config={config}
        busy={busy}
        patch={savePatch}
      />
    </>
  );
}
