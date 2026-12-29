// Settings > Providers > one provider > Details (board 1PBB-2): the settings most people never open. The host takes them
// with set_provider_instance and lists only the names of what is set, never the values.
import "../i18n/groups/providers.ts";
import { useId, useState } from "react";
import { supportsAutoCompactWindow } from "@goat2/client";
import { confirmDialog } from "../surfaces.ts";
import { useWebT, webT, type WebTranslationKey } from "../i18n/index.ts";
import { ANTIGRAVITY_AUTH_MODES, AntigravityDetailsFields } from "./AntigravityAuthSection.tsx";
import { AsideDetailsFields } from "./AsideDetailsFields.tsx";
import { AutoCompactPresets, autoCompactWindowPayload, formatAutoCompactWindow, savedAutoCompactWindow } from "./AutoCompactPresets.tsx";
import { useAction, useProviderCall } from "./context.tsx";
import { INSTALLING, wireInstance } from "./providerInstance.ts";
import { Button, Chevron, ErrorLine, FAINT, INK, LinkButton, Row, Toggle, text } from "./ui.tsx";
import { titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

const ACP_DISTRIBUTIONS: ReadonlyArray<readonly [string, { key: WebTranslationKey } | { text: string }]> = [
  ["auto", { key: "providers.details.distAuto" }],
  ["binary", { key: "providers.details.distBinary" }],
  ["npx", { text: "npx" }],
  ["uvx", { text: "uvx" }],
];

const optionLabel = (label: { key: WebTranslationKey } | { text: string }, tr: (key: WebTranslationKey) => string) => ("key" in label ? tr(label.key) : label.text);

/** What a shell takes as a variable name; the Add button and the hint under it share the rule. */
const ENV_VAR_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;

/** Match GOAT v1 `CLAUDE_AUTO_COMPACT_WINDOW_PATTERN` (`100_000..=1_000_000`). */
const CLAUDE_AUTO_COMPACT_WINDOW_PATTERN = /^(?:[1-9]\d{5}|1000000)$/;

export function validateAutoCompactWindow(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  return CLAUDE_AUTO_COMPACT_WINDOW_PATTERN.test(trimmed)
    ? null
    : webT("providers.details.autoCompactInvalid");
}

/** Validate OpenCode external `serverUrl` (`http://` or `https://`, no embedded credentials). */
export function validateOpenCodeServerUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/[\r\n\0\s]/.test(trimmed)) {
    return webT("providers.details.urlInvalid");
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return webT("providers.details.urlScheme");
    }
    if (parsed.username || parsed.password) {
      return webT("providers.details.urlCredentials");
    }
    return null;
  } catch {
    return webT("providers.details.urlInvalid");
  }
}

/** The collapsed "Details" row of a provider and its settings: program, arguments, home folder, variables, version. */
export function ProviderDetailsSection({ e, open, onToggle }: { e: ServerProviderEntry; open: boolean; onToggle: () => void }) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const [name, setName] = useState(e.displayName ?? "");
  const [program, setProgram] = useState("");
  const [launchArgs, setLaunchArgs] = useState("");
  const [autoCompactWindow, setAutoCompactWindow] = useState("");
  const [autoCompactError, setAutoCompactError] = useState<string | null>(null);
  const [opencodeServerUrl, setOpencodeServerUrl] = useState("");
  const [opencodeServerUrlError, setOpencodeServerUrlError] = useState<string | null>(null);
  const [opencodeServerPassword, setOpencodeServerPassword] = useState("");
  const [home, setHome] = useState("");
  const [shadowHome, setShadowHome] = useState("");
  const [agyMethod, setAgyMethod] = useState(() => {
    const t = e.probe.auth.type;
    return t && ANTIGRAVITY_AUTH_MODES.some(([id]) => id === t) ? t : "oauth-personal";
  });
  const [agyApiKey, setAgyApiKey] = useState("");
  const [agyGcpProject, setAgyGcpProject] = useState("");
  const [agyGcpLocation, setAgyGcpLocation] = useState("");
  const [acpCommandPath, setAcpCommandPath] = useState("");
  const [acpCommandArgs, setAcpCommandArgs] = useState("");
  const [acpAuthMethodId, setAcpAuthMethodId] = useState("");
  const [acpDistribution, setAcpDistribution] = useState("auto");
  const [varName, setVarName] = useState("");
  const [varValue, setVarValue] = useState("");
  // The draft follows the entry during render: a new instance resets the form, a new display name the name, and a
  // reported Antigravity auth mode is adopted; signed out (no auth.type) keeps the selected mode (e.g. oauth-business).
  const [draftSource, setDraftSource] = useState({ instanceId: e.instanceId, displayName: e.displayName, authType: e.probe.auth.type });
  if (draftSource.instanceId !== e.instanceId || draftSource.displayName !== e.displayName || draftSource.authType !== e.probe.auth.type) {
    setDraftSource({ instanceId: e.instanceId, displayName: e.displayName, authType: e.probe.auth.type });
    const t = e.probe.auth.type;
    const reportedAgyMethod = t && ANTIGRAVITY_AUTH_MODES.some(([id]) => id === t) ? t : null;
    if (draftSource.instanceId !== e.instanceId) {
      setName(e.displayName ?? "");
      setAgyMethod(reportedAgyMethod ?? "oauth-personal");
      setProgram(""); setLaunchArgs(""); setAutoCompactWindow(""); setAutoCompactError(null);
      setOpencodeServerUrl(""); setOpencodeServerUrlError(null); setOpencodeServerPassword("");
      setHome(""); setShadowHome("");
      setAgyApiKey(""); setAgyGcpProject(""); setAgyGcpLocation("");
      setAcpCommandPath(""); setAcpCommandArgs(""); setAcpAuthMethodId(""); setAcpDistribution("auto");
      setVarName(""); setVarValue("");
    } else if (draftSource.displayName !== e.displayName) setName(e.displayName ?? "");
    if (draftSource.instanceId === e.instanceId && draftSource.authType !== e.probe.auth.type && reportedAgyMethod) setAgyMethod(reportedAgyMethod);
  }
  const config = e.config ?? [];
  const variables = e.environment ?? [];
  const varHintId = useId();
  const badVarName = varName.trim() !== "" && !ENV_VAR_NAME.test(varName.trim());
  const homeKey = HOME_KEYS[e.driver];
  const customHome = homeKey ? config.includes(homeKey) : false;
  const canConfigureAutoCompact = supportsAutoCompactWindow(e);
  const autoCompactSaved = savedAutoCompactWindow(e);
  const isOpencode = e.driver === "opencode";
  const isAside = e.driver === "aside";
  const isCodexExtra = e.driver === "codex" && e.instanceId !== e.driver;
  const isAntigravity = e.driver === "antigravity";
  const isDefaultAntigravity = isAntigravity && e.instanceId === e.driver;
  const isAcp = e.driver === "acpRegistry";
  const showMiniMaxQuota = isAcp && (e.acpAgentId === "minimax-code" || config.includes("source") || config.includes("readMiniMaxCodeQuota"));
  // Board 1PBB-2 / principle 5: the collapsed row prints what is inside.
  const summary = [
    e.probe.binaryPath ? tr("providers.details.summary.program", { path: e.probe.binaryPath }) : null,
    config.includes("launchArgs") ? tr("providers.details.summary.customArgs") : null,
    config.includes("autoCompactWindow") ? tr("providers.details.summary.autoCompact") : null,
    config.includes("serverUrl") ? tr("providers.details.summary.externalServer") : null,
    isAside && config.includes("apiToken") ? tr("providers.aside.summaryToken") : null,
    isAside && config.includes("apiUrl") ? tr("providers.aside.apiUrl") : null,
    isAside && config.includes("asideAccount") ? tr("providers.aside.account") : null,
    isAside && config.includes("asideProfile") ? tr("providers.aside.profile") : null,
    isAside && config.includes("asideHost") ? tr("providers.aside.host") : null,
    isAside && e.shareActiveThreadMcp ? tr("providers.aside.shareThread") : null,
    isDefaultAntigravity && config.includes("useSystemLogin") ? tr("providers.details.summary.agySystemLogin") : null,
    variables.length ? tr(variables.length === 1 ? "providers.details.summary.variablesOne" : "providers.details.summary.variablesOther", { count: variables.length }) : null,
    customHome ? tr("providers.details.summary.customHome") : null,
    config.includes("shadowHomePath") ? tr("providers.details.summary.shadowHome") : null,
    tr("providers.details.summary.id", { id: e.instanceId }),
  ].filter(Boolean).join(" · ");
  // Settings go to the host with set_provider_instance (lane E: config keys per driver, variables write-only; the
  // providers frame lists names only). Omitted keys stay; null removes.
  const patch = (key: string, body: { config?: Record<string, string | null>; environment?: Array<{ name: string; value: string | null; sensitive?: boolean }> }) =>
    act.run(key, () => call("goat2.setProviderInstance", { ...wireInstance(e, {}), ...body }));
  const save = () => act.run("name", () => call("goat2.setProviderInstance", wireInstance(e, { displayName: name.trim() || null })));
  // Fields lock while a write is in flight, so a success handler that clears its field never wipes the next entry.
  const field = (label: string, value: string, set: (v: string) => void, placeholder: string, secret = false, problemId?: string) => (
    <input aria-label={label} value={value} placeholder={placeholder} type={secret ? "password" : "text"} autoComplete="off" onChange={(ev) => set(ev.target.value)}
      disabled={act.busy !== null} aria-invalid={problemId ? true : undefined} aria-describedby={problemId}
      style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: "calc(var(--radius-control) - 2px)", boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", opacity: act.busy !== null ? 0.6 : 1, ...text(13) }} />
  );
  const selectStyle = {
    appearance: "none" as const, WebkitAppearance: "none" as const,
    boxSizing: "border-box" as const, height: 28, padding: "0 28px 0 9px", borderRadius: "calc(var(--radius-mark) + 1px)", border: "1px solid var(--goat2-input-border, #DFDFDF)",
    backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)", opacity: act.busy !== null ? 0.6 : 1, ...text(13),
  };
  const installRunning = Boolean(e.install && INSTALLING.has(e.install.phase));
  const canReinstall = e.probe.installed && e.setup?.canInstall === true && !installRunning;
  // Only a CLI this machine's GOAT installed itself can be removed here (the host says so with canRemove).
  const canRemoveCli = !isAcp && e.install?.canRemove === true && !installRunning;
  const removeCli = () => act.run("remove-cli", async () => {
    const confirmed = await confirmDialog(tr("providers.details.removeCliConfirm", { name: titleParts(e).name }), { variant: "destructive", initialFocus: "cancel" });
    if (confirmed) await call("providerInstall.remove", { instanceId: e.instanceId });
  });
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingBlock: 16 }}>
      <LinkButton onClick={onToggle} expanded={open} title={summary}>
        {/* Truncate long program paths to a single line; full summary stays in HintTooltip and expanded rows. */}
        <Chevron open={open} /><span style={{ ...text(13, INK, 500), flexShrink: 0, whiteSpace: "nowrap" }}>{tr("providers.details.title")}</span><span style={{ ...text(12, FAINT), flex: "1 1 0%", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{summary}</span>
      </LinkButton>
      {open ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingLeft: 22 }}>
          <Row label={tr("providers.details.program")} actions={config.includes("binaryPath")
            ? <Button onClick={() => void patch("program-clear", { config: { binaryPath: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
            : <Button onClick={() => void patch("program", { config: { binaryPath: program.trim() } }).then((ok) => { if (ok) setProgram(""); })} disabled={act.busy !== null || !program.trim()}>{tr("providers.action.set")}</Button>}>
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>{e.probe.binaryPath ?? tr("providers.details.notFound")}{config.includes("binaryPath") ? <span style={{ color: FAINT }}>{" · "}{tr("providers.details.setHere")}</span> : null}</span>
              {!config.includes("binaryPath") ? field(tr("providers.details.programPath"), program, setProgram, tr("providers.details.programPlaceholder")) : null}
            </div>
          </Row>
          <Row label={tr("providers.details.launchArgs")} actions={config.includes("launchArgs")
            ? <Button onClick={() => void patch("launch-args-clear", { config: { launchArgs: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
            : <Button onClick={() => void patch("launch-args", { config: { launchArgs: launchArgs.trim() } }).then((ok) => { if (ok) setLaunchArgs(""); })} disabled={act.busy !== null || !launchArgs.trim()}>{tr("providers.action.set")}</Button>}>
            {config.includes("launchArgs") ? tr("providers.details.launchArgsSet") : field(tr("providers.details.launchArgs"), launchArgs, setLaunchArgs, tr("providers.details.launchArgsPlaceholder"))}
          </Row>
          {canConfigureAutoCompact ? (
            <Row label={tr("providers.details.autoCompact")} actions={config.includes("autoCompactWindow")
              ? <Button onClick={() => { setAutoCompactError(null); void patch("auto-compact-clear", { config: { autoCompactWindow: null } }); }} disabled={act.busy !== null}>{tr("providers.action.clear")}</Button>
              : <Button onClick={() => {
                  const trimmed = autoCompactWindow.trim();
                  const validationError = validateAutoCompactWindow(trimmed);
                  if (validationError) { setAutoCompactError(validationError); return; }
                  setAutoCompactError(null);
                  void patch("auto-compact", { config: { autoCompactWindow: trimmed } }).then((ok) => { if (ok) setAutoCompactWindow(""); });
                }} disabled={act.busy !== null || !autoCompactWindow.trim()}>{tr("providers.action.set")}</Button>}>
              <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 6 }}>
                <AutoCompactPresets value={autoCompactSaved} disabled={act.busy !== null} label={tr("providers.details.autoCompact")}
                  onPick={(tokens) => {
                    setAutoCompactError(null);
                    void act.run("auto-compact-preset", () => call("goat2.setProviderInstance", autoCompactWindowPayload(e, tokens))).then((ok) => { if (ok) setAutoCompactWindow(""); });
                  }} />
                {config.includes("autoCompactWindow")
                  ? <span>{tr("providers.details.configured")}{typeof autoCompactSaved === "number" ? " · " + formatAutoCompactWindow(autoCompactSaved) : null}</span>
                  : field(tr("providers.details.autoCompact"), autoCompactWindow, (v) => {
                    setAutoCompactWindow(v);
                    setAutoCompactError(v.trim() ? validateAutoCompactWindow(v) : null);
                  }, tr("providers.details.autoCompactPlaceholder"))}
                <ErrorLine error={autoCompactError} />
              </div>
            </Row>
          ) : null}
          {isOpencode ? (
            <>
              <Row label={tr("providers.details.serverUrl")} actions={config.includes("serverUrl")
                ? <Button onClick={() => { setOpencodeServerUrlError(null); void patch("opencode-url-clear", { config: { serverUrl: null } }); }} disabled={act.busy !== null}>{tr("providers.action.clear")}</Button>
                : <Button onClick={() => {
                    const trimmed = opencodeServerUrl.trim();
                    const validationError = validateOpenCodeServerUrl(trimmed);
                    if (validationError) { setOpencodeServerUrlError(validationError); return; }
                    setOpencodeServerUrlError(null);
                    void patch("opencode-url", { config: { serverUrl: trimmed } }).then((ok) => { if (ok) setOpencodeServerUrl(""); });
                  }} disabled={act.busy !== null || !opencodeServerUrl.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("serverUrl") ? (
                  tr("providers.details.configured")
                ) : (
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    {field(tr("providers.details.serverUrl"), opencodeServerUrl, (v) => {
                      setOpencodeServerUrl(v);
                      setOpencodeServerUrlError(v.trim() ? validateOpenCodeServerUrl(v) : null);
                    }, "http://127.0.0.1:4096")}
                    <ErrorLine error={opencodeServerUrlError} />
                  </div>
                )}
              </Row>
              <Row label={tr("providers.details.serverPassword")} actions={config.includes("serverPassword")
                ? <Button onClick={() => void patch("opencode-password-clear", { config: { serverPassword: null } })} disabled={act.busy !== null}>{tr("providers.action.clear")}</Button>
                : <Button onClick={() => { const val = opencodeServerPassword.trim(); setOpencodeServerPassword(""); void patch("opencode-password", { config: { serverPassword: val } }); }} disabled={act.busy !== null || !opencodeServerPassword.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("serverPassword") ? tr("providers.details.configured") : field(tr("providers.details.serverPassword"), opencodeServerPassword, setOpencodeServerPassword, tr("providers.details.serverPasswordPlaceholder"), true)}
              </Row>
            </>
          ) : null}
          {isAside ? (
            <AsideDetailsFields
              instanceId={e.instanceId}
              config={config}
              sharesActiveThread={e.shareActiveThreadMcp === true}
              busy={act.busy !== null}
              patch={patch}
              field={field}
              validateUrl={validateOpenCodeServerUrl}
            />
          ) : null}
          {homeKey ? (
            <Row label={tr("providers.details.homeFolder")} actions={customHome
              ? <Button onClick={() => void patch("home-clear", { config: { [homeKey]: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
              : <Button onClick={() => void patch("home", { config: { [homeKey]: home.trim() } }).then((ok) => { if (ok) setHome(""); })} disabled={act.busy !== null || !home.trim()}>{tr("providers.action.set")}</Button>}>
              {customHome ? tr("providers.details.customHomeSet") : field(tr("providers.details.homeFolder"), home, setHome, tr("providers.details.homePlaceholder"))}
            </Row>
          ) : null}
          {isCodexExtra ? (
            <Row label={tr("providers.details.shadowHome")} actions={config.includes("shadowHomePath")
              ? <Button onClick={() => void patch("shadow-home-clear", { config: { shadowHomePath: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
              : <Button onClick={() => void patch("shadow-home", { config: { shadowHomePath: shadowHome.trim() } }).then((ok) => { if (ok) setShadowHome(""); })} disabled={act.busy !== null || !shadowHome.trim()}>{tr("providers.action.set")}</Button>}>
              {config.includes("shadowHomePath") ? tr("providers.details.shadowHomeSet") : field(tr("providers.details.shadowHome"), shadowHome, setShadowHome, tr("providers.details.shadowHomePlaceholder"))}
            </Row>
          ) : null}
          {isAntigravity ? (
            <AntigravityDetailsFields
              isDefaultAntigravity={isDefaultAntigravity}
              config={config}
              busy={act.busy !== null}
              selectStyle={selectStyle}
              agyMethod={agyMethod}
              setAgyMethod={setAgyMethod}
              agyApiKey={agyApiKey}
              setAgyApiKey={setAgyApiKey}
              agyGcpProject={agyGcpProject}
              setAgyGcpProject={setAgyGcpProject}
              agyGcpLocation={agyGcpLocation}
              setAgyGcpLocation={setAgyGcpLocation}
              patch={patch}
              field={field}
            />
          ) : null}
          {isAcp ? (
            <>
              <Row label={tr("providers.catalog.customCommandPath")} actions={config.includes("commandPath")
                ? <Button onClick={() => void patch("acp-cmd-clear", { config: { commandPath: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
                : <Button onClick={() => void patch("acp-cmd", { config: { commandPath: acpCommandPath.trim() } }).then((ok) => { if (ok) setAcpCommandPath(""); })} disabled={act.busy !== null || !acpCommandPath.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("commandPath") ? tr("providers.details.customCommandSet") : field(tr("providers.details.acpCommandPath"), acpCommandPath, setAcpCommandPath, tr("providers.details.acpCommandPathPlaceholder"))}
              </Row>
              <Row label={tr("providers.details.commandArgs")} actions={config.includes("commandArgs")
                ? <Button onClick={() => void patch("acp-args-clear", { config: { commandArgs: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
                : <Button onClick={() => void patch("acp-args", { config: { commandArgs: acpCommandArgs.trim() } }).then((ok) => { if (ok) setAcpCommandArgs(""); })} disabled={act.busy !== null || !acpCommandArgs.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("commandArgs") ? tr("providers.details.commandArgsSet") : field(tr("providers.details.acpCommandArgs"), acpCommandArgs, setAcpCommandArgs, "acp --stdio")}
              </Row>
              <Row label={tr("providers.details.authMethod")} actions={config.includes("authMethodId")
                ? <Button onClick={() => void patch("acp-auth-clear", { config: { authMethodId: null } })} disabled={act.busy !== null}>{tr("providers.action.useDefault")}</Button>
                : <Button onClick={() => void patch("acp-auth", { config: { authMethodId: acpAuthMethodId.trim() } }).then((ok) => { if (ok) setAcpAuthMethodId(""); })} disabled={act.busy !== null || !acpAuthMethodId.trim()}>{tr("providers.action.set")}</Button>}>
                {config.includes("authMethodId") ? tr("providers.details.authMethodSet") : field(tr("providers.details.acpAuthMethod"), acpAuthMethodId, setAcpAuthMethodId, tr("providers.details.authMethodPlaceholder"))}
              </Row>
              <Row label={tr("providers.details.distribution")} actions={config.includes("distribution")
                ? <Button onClick={() => {
                  const prev = acpDistribution;
                  setAcpDistribution("auto");
                  void patch("acp-dist-clear", { config: { distribution: null } }).then((ok) => { if (!ok) setAcpDistribution(prev); });
                }} disabled={act.busy !== null}>{tr("providers.details.useAuto")}</Button>
                : null}>
                <select aria-label={tr("providers.details.distributionAria")} value={acpDistribution} disabled={act.busy !== null} style={selectStyle}
                  onChange={(ev) => {
                    const prev = acpDistribution;
                    const next = ev.target.value;
                    setAcpDistribution(next);
                    void patch("acp-dist", { config: { distribution: next } }).then((ok) => { if (!ok) setAcpDistribution(prev); });
                  }}>
                  {ACP_DISTRIBUTIONS.map(([id, label]) => <option key={id} value={id}>{optionLabel(label, tr)}</option>)}
                </select>
              </Row>
              {showMiniMaxQuota ? (
                <Row label={tr("providers.details.minimaxQuota")}>
                  <Toggle on={config.includes("readMiniMaxCodeQuota")} label={tr("providers.details.minimaxQuotaAria")} disabled={act.busy !== null}
                    onChange={(on) => void patch("minimax-quota", { config: { readMiniMaxCodeQuota: on ? "true" : "false" } })} />
                </Row>
              ) : null}
            </>
          ) : null}
          <Row label={tr("providers.details.variables")}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {variables.length === 0 ? <span style={{ color: FAINT }}>{tr("providers.details.none")}</span> : variables.map((v) => (
                <span key={v} style={{ alignItems: "center", display: "flex", gap: 8 }}>
                  <span style={{ fontFamily: "ui-monospace, Menlo, monospace", fontSize: 12 }}>{v}</span>
                  <Button label={tr("providers.details.removeVar", { name: v })} onClick={() => void patch(`var-${v}`, { environment: [{ name: v, value: null }] })} disabled={act.busy !== null}>{tr("providers.action.remove")}</Button>
                </span>
              ))}
              <span data-var-name-row="" style={{ alignItems: "center", display: "flex", gap: 6 }}>
                {field(tr("providers.details.varName"), varName, setVarName, "NAME", false, badVarName ? varHintId : undefined)}
                {field(tr("providers.details.varValue"), varValue, setVarValue, tr("providers.details.varValuePlaceholder"), true)}
                <Button disabled={act.busy !== null || !ENV_VAR_NAME.test(varName.trim())}
                  onClick={() => { const nm = varName.trim(); const val = varValue; setVarValue(""); void patch("var-add", { environment: [{ name: nm, value: val, sensitive: true }] }).then((ok) => { if (ok) setVarName(""); }); }}>{tr("providers.action.add")}</Button>
              </span>
              {badVarName ? <div id={varHintId} data-var-name-hint="" style={text(12, "var(--goat2-danger)")}>{tr("providers.envVar.invalidName")}</div> : null}
            </div>
          </Row>
          <Row
            label={tr("providers.details.version")}
            actions={e.probe.installed ? (
              <>
                {canReinstall ? (
                  <Button
                    actionId="reinstall"
                    disabled={act.busy !== null}
                    onClick={() => void act.run("reinstall", () => call("providerInstall.start", { instanceId: e.instanceId }))}
                  >
                    {act.busy === "reinstall" ? tr("providers.action.reinstalling") : tr("providers.action.reinstall")}
                  </Button>
                ) : null}
                {/* An install with the vendor's installer always takes the latest release, so it is also the update. */}
                {canReinstall ? (
                  <Button actionId="update-cli" disabled={act.busy !== null} onClick={() => void act.run("update", () => call("server.updateProvider", { instanceId: e.instanceId, provider: e.driver }))}>
                    {act.busy === "update" ? tr("providers.action.installing") : tr("providers.details.updateCli")}
                  </Button>
                ) : null}
              </>
            ) : undefined}
          >
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span>{e.probe.version ?? tr("providers.details.unknown")}</span>
              {e.probe.installed && e.setup?.canInstall !== true ? <span style={text(12, FAINT)}>{tr("providers.details.updateElsewhere")}</span> : null}
            </div>
          </Row>
          {canRemoveCli ? (
            <Row
              label={tr("providers.details.managedCli")}
              actions={<Button danger actionId="remove-cli" disabled={act.busy !== null} onClick={() => void removeCli()}>{act.busy === "remove-cli" ? tr("providers.action.removing") : tr("providers.details.removeCli")}</Button>}
            >
              <span style={text(12, FAINT)}>{tr("providers.details.removeCliHint")}</span>
            </Row>
          ) : null}
          <Row label={tr("providers.details.instanceId")}>{e.instanceId}</Row>
          {e.driver !== "acpRegistry" ? (
            <Row label={tr("providers.details.accountLabel")} actions={<Button onClick={() => void save()} disabled={act.busy !== null || name.trim() === (e.displayName ?? "")}>{tr("providers.action.save")}</Button>}>
              {field(tr("providers.details.accountLabel"), name, setName, e.accountName ?? tr("providers.details.accountLabelPlaceholder"))}
            </Row>
          ) : null}
          <ErrorLine error={act.error} />
        </div>
      ) : null}
    </div>
  );
}

/** The home-folder setting each driver takes (lane E providers module: codex and claudeAgent homePath). */
const HOME_KEYS: Readonly<Record<string, string>> = { codex: "homePath", claudeAgent: "homePath" };
