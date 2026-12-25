// Antigravity authentication details and account-storage note for ProviderDetail.
import "../i18n/groups/providers.ts";
import type { CSSProperties, ReactNode } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Button, FAINT, Row, Toggle, text } from "./ui.tsx";
import type { ServerProviderEntry } from "./wire.ts";

export const ANTIGRAVITY_AUTH_MODES: ReadonlyArray<
  readonly [string, { key: WebTranslationKey } | { text: string }]
> = [
  ["oauth-personal", { key: "providers.details.agyGoogleAccount" }],
  ["oauth-business", { text: "Gemini Enterprise" }],
  ["gemini-api-key", { key: "providers.details.geminiApiKey" }],
  ["agent-platform", { text: "Agent Platform" }],
];

function optionLabel(
  label: { key: WebTranslationKey } | { text: string },
  tr: ReturnType<typeof useWebT>,
): string {
  return "key" in label ? tr(label.key) : label.text;
}

export function AntigravityLoginNote({ e }: { e: ServerProviderEntry }) {
  const tr = useWebT();
  const a = e.probe.auth;
  const config = e.config ?? [];
  const isDefaultOAuth =
    e.driver === "antigravity" &&
    e.instanceId === e.driver &&
    (!a.type || a.type === "oauth-personal" || a.type === "oauth-business");
  if (!isDefaultOAuth) return null;
  return (
    <div style={text(12, FAINT)}>
      {tr(
        config.includes("useSystemLogin")
          ? "providers.auth.agySystemLoginNote"
          : "providers.auth.agyIsolatedLoginNote",
      )}
    </div>
  );
}

export function AntigravityDetailsFields({
  isDefaultAntigravity,
  config,
  busy,
  selectStyle,
  agyMethod,
  setAgyMethod,
  agyApiKey,
  setAgyApiKey,
  agyGcpProject,
  setAgyGcpProject,
  agyGcpLocation,
  setAgyGcpLocation,
  patch,
  field,
}: {
  isDefaultAntigravity: boolean;
  config: readonly string[];
  busy: boolean;
  selectStyle: CSSProperties;
  agyMethod: string;
  setAgyMethod: (v: string) => void;
  agyApiKey: string;
  setAgyApiKey: (v: string) => void;
  agyGcpProject: string;
  setAgyGcpProject: (v: string) => void;
  agyGcpLocation: string;
  setAgyGcpLocation: (v: string) => void;
  patch: (key: string, body: { config?: Record<string, string | null> }) => Promise<boolean>;
  field: (label: string, value: string, set: (v: string) => void, placeholder: string, secret?: boolean) => ReactNode;
}) {
  const tr = useWebT();
  const showAgySystemLogin =
    isDefaultAntigravity && (agyMethod === "oauth-personal" || agyMethod === "oauth-business");
  const showAgyApiKey =
    agyMethod === "gemini-api-key" || agyMethod === "agent-platform" || config.includes("apiKey");
  const showAgyGcp =
    agyMethod === "oauth-business" ||
    agyMethod === "agent-platform" ||
    config.includes("gcpProject") ||
    config.includes("gcpLocation");

  return (
    <>
      <Row label={tr("providers.details.authMode")}>
        <select
          aria-label={tr("providers.details.authMode")}
          value={agyMethod}
          disabled={busy}
          style={selectStyle}
          onChange={(ev) => {
            const prev = agyMethod;
            const next = ev.target.value;
            setAgyMethod(next);
            void patch("agy-method", { config: { authMethod: next } }).then((ok) => {
              if (!ok) setAgyMethod(prev);
            });
          }}
        >
          {ANTIGRAVITY_AUTH_MODES.map(([id, label]) => (
            <option key={id} value={id}>
              {optionLabel(label, tr)}
            </option>
          ))}
        </select>
      </Row>
      {showAgySystemLogin ? (
        <Row label={tr("providers.details.agySystemLogin")}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <Toggle
              on={config.includes("useSystemLogin")}
              label={tr("providers.details.agySystemLoginAria")}
              disabled={busy}
              onChange={(on) =>
                void patch("agy-system-login", { config: { useSystemLogin: on ? "true" : "false" } })
              }
            />
            <span style={text(12, FAINT)}>{tr("providers.details.agySystemLoginHint")}</span>
          </div>
        </Row>
      ) : null}
      {showAgyApiKey ? (
        <Row
          label={tr("providers.details.apiKey")}
          actions={
            config.includes("apiKey") ? (
              <Button onClick={() => void patch("agy-key-clear", { config: { apiKey: null } })} disabled={busy}>
                {tr("providers.action.clear")}
              </Button>
            ) : (
              <Button
                onClick={() => {
                  const val = agyApiKey.trim();
                  setAgyApiKey("");
                  void patch("agy-key", { config: { apiKey: val } });
                }}
                disabled={busy || !agyApiKey.trim()}
              >
                {tr("providers.action.set")}
              </Button>
            )
          }
        >
          {config.includes("apiKey")
            ? tr("providers.details.apiKeyStored")
            : field(tr("providers.details.geminiApiKey"), agyApiKey, setAgyApiKey, tr("providers.details.apiKeyPlaceholder"), true)}
        </Row>
      ) : null}
      {showAgyGcp ? (
        <>
          <Row
            label={tr("providers.details.gcpProject")}
            actions={
              config.includes("gcpProject") ? (
                <Button onClick={() => void patch("agy-project-clear", { config: { gcpProject: null } })} disabled={busy}>
                  {tr("providers.action.clear")}
                </Button>
              ) : (
                <Button
                  onClick={() =>
                    void patch("agy-project", { config: { gcpProject: agyGcpProject.trim() } }).then((ok) => {
                      if (ok) setAgyGcpProject("");
                    })
                  }
                  disabled={busy || !agyGcpProject.trim()}
                >
                  {tr("providers.action.set")}
                </Button>
              )
            }
          >
            {config.includes("gcpProject")
              ? tr("providers.details.gcpProjectSet")
              : field(tr("providers.details.gcpProject"), agyGcpProject, setAgyGcpProject, "my-gcp-project")}
          </Row>
          <Row
            label={tr("providers.details.gcpLocation")}
            actions={
              config.includes("gcpLocation") ? (
                <Button onClick={() => void patch("agy-location-clear", { config: { gcpLocation: null } })} disabled={busy}>
                  {tr("providers.action.clear")}
                </Button>
              ) : (
                <Button
                  onClick={() =>
                    void patch("agy-location", { config: { gcpLocation: agyGcpLocation.trim() } }).then((ok) => {
                      if (ok) setAgyGcpLocation("");
                    })
                  }
                  disabled={busy || !agyGcpLocation.trim()}
                >
                  {tr("providers.action.set")}
                </Button>
              )
            }
          >
            {config.includes("gcpLocation")
              ? tr("providers.details.gcpLocationSet")
              : field(tr("providers.details.gcpLocation"), agyGcpLocation, setAgyGcpLocation, "us-central1")}
          </Row>
        </>
      ) : null}
    </>
  );
}
