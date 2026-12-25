// Parts of Settings > Channels > Slack shared by the page and its setup wizard: the credential field, the token
// prefix check with its one-click move, copy feedback, the manifest panel, the channel picker and Step 3's checks.
// Token values are never echoed back: checks name the token's kind, read from its prefix.
import { useRef, useState, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { Button, Chevron, FAINT, FONT, INK, MUTED, text } from "../providers/ui.tsx";
import {
  checkSlackTokenField,
  copySlackText,
  slackManifestBundle,
  DEFAULT_SLACK_APP_NAME,
  SLACK_APP_NAME_MAX_LENGTH,
  SLACK_MANIFEST_PRESETS,
  type SlackManifestPreset,
  type SlackManifestToolOptIns,
  type SlackTokenField,
} from "./slackManifest.ts";
import {
  filterSlackChannelOptions,
  type SlackChannelOption,
  type SlackCheckState,
  type SlackSetupCheck,
  type TypedCredentials,
} from "./slackSettingsModel.ts";
import {
  BORDER, BORDER_STRONG, DANGER, MONO, SURFACE, SURFACE_MUTED, boxStyle, choicePillStyle, codeChipStyle, colGap,
  disclosureBtnStyle, inputStyle, pillStyle, primaryLinkStyle, rowBetween, rowCenter,
} from "./slackSettingsStyles.ts";

/** Puts a node (a code chip, a mono span) where a catalog template has {name}, so word order stays the translator's. */
export function withNode(template: string, name: string, node: ReactNode): ReactNode {
  const marker = "{" + name + "}";
  const at = template.indexOf(marker);
  if (at < 0) return template;
  return <>{template.slice(0, at)}{node}{template.slice(at + marker.length)}</>;
}

/** A neutral button like ui.tsx's Button that also carries data attributes for the page's tests and styles. */
export function ActionButton({ children, onClick, disabled, label, primary, data }: {
  readonly children: ReactNode;
  readonly onClick: () => void;
  readonly disabled?: boolean | undefined;
  readonly label?: string | undefined;
  readonly primary?: boolean | undefined;
  readonly data: Readonly<Record<string, string>>;
}) {
  const fg = primary ? "var(--goat2-primary-ink, #FFFFFF)" : INK;
  return (
    <button
      type="button" onClick={onClick} disabled={disabled} aria-label={label} {...data}
      style={{
        all: "unset", boxSizing: "border-box", display: "flex", alignItems: "center", gap: 6, height: 28, paddingInline: 12, borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
        cursor: disabled ? "default" : "pointer", opacity: disabled ? 0.5 : 1, flexShrink: 0, color: fg,
        ...(primary ? { backgroundColor: INK } : { boxShadow: BORDER_STRONG + " 0px 0px 0px 1px inset" }),
      }}
    >
      <span style={{ ...text(13, fg, 500), display: "inline-flex", alignItems: "center", gap: 6, lineHeight: "16px", whiteSpace: "nowrap" }}>{children}</span>
    </button>
  );
}

export interface CredentialFieldProps {
  readonly id: string;
  readonly fieldKey: keyof TypedCredentials;
  readonly label: string;
  readonly description: string;
  readonly stored: boolean;
  readonly placeholder: string;
  readonly value: string;
  readonly revealed: boolean;
  readonly disabled: boolean;
  readonly onChange: (value: string) => void;
  readonly onToggleReveal: () => void;
}

export function CredentialField({ id, fieldKey, label, description, stored, placeholder, value, revealed, disabled, onChange, onToggleReveal }: CredentialFieldProps) {
  const t = useWebT();
  const canReveal = value.length > 0;
  return (
    <div style={colGap(6)}>
      <div style={rowBetween}>
        <label htmlFor={id} style={text(13, INK, 500)}>{label}</label>
        {stored ? <span data-credential-stored={fieldKey} style={pillStyle("neutral")}>{t("settings.slack.credential.stored")}</span> : null}
      </div>
      <div style={text(12, MUTED)}>{description}</div>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <input
          id={id}
          data-credential-input={fieldKey}
          type={canReveal && revealed ? "text" : "password"}
          autoComplete="off"
          spellCheck={false}
          disabled={disabled}
          value={value}
          placeholder={stored ? t("settings.slack.credential.storedPlaceholder") : placeholder}
          onChange={(e) => onChange(e.target.value)}
          style={{ ...inputStyle(disabled), flex: "1 1 0%", fontFamily: canReveal ? MONO : FONT }}
        />
        {canReveal ? (
          <Button
            onClick={onToggleReveal}
            disabled={disabled}
            label={t(revealed ? "settings.slack.credential.hideAria" : "settings.slack.credential.showAria", { field: label })}
          >
            {revealed ? t("settings.slack.credential.hide") : t("settings.slack.credential.show")}
          </Button>
        ) : null}
      </div>
    </div>
  );
}

/** Shorter than this, a value that matches no prefix is still being typed: say nothing yet. */
const INVALID_HINT_MIN_LENGTH = 5;

/** What is wrong with a pasted token, by kind only, with a one-click move when it belongs in the other field. */
export function TokenCheckNotice({ field, value, disabled, onSwap }: {
  readonly field: SlackTokenField;
  readonly value: string;
  readonly disabled: boolean;
  readonly onSwap: () => void;
}) {
  const t = useWebT();
  const check = checkSlackTokenField(field, value);
  if (check.kind === "empty" || check.kind === "ok") return null;
  if (check.kind === "invalid" && value.trim().length < INVALID_HINT_MIN_LENGTH) return null;
  const message =
    check.kind === "swap"
      ? t(check.belongsIn === "botToken" ? "settings.slack.token.swapAppToBot" : "settings.slack.token.swapBotToApp")
      : check.kind === "wrong_kind"
        ? check.found === "user"
          ? t("settings.slack.token.userToken")
          : t("settings.slack.token.otherToken", { expected: field === "appToken" ? "xapp-" : "xoxb-" })
        : t(field === "appToken" ? "settings.slack.token.invalidApp" : "settings.slack.token.invalidBot");
  return (
    <div role="status" data-slack-token-check={field} style={{ ...rowBetween, ...boxStyle(BORDER_STRONG) }}>
      <span style={{ ...text(12, INK), minWidth: 0, flex: "1 1 220px" }}>{message}</span>
      {check.kind === "swap" ? (
        <ActionButton
          onClick={onSwap}
          disabled={disabled}
          label={t("settings.slack.token.swapAria", {
            field: t(check.belongsIn === "botToken" ? "settings.slack.credentials.botToken.label" : "settings.slack.credentials.appToken.label"),
          })}
          data={{ "data-slack-token-swap": field }}
        >
          {t("settings.slack.token.swapButton")}
        </ActionButton>
      ) : null}
    </div>
  );
}

export type CopyFeedback = { readonly tone: "ok" | "error"; readonly text: string } | null;

/** Copies and reports how it went; the newest press wins. */
export function useSlackCopy(): { readonly feedback: CopyFeedback; readonly copy: (value: string, copiedText: string) => Promise<void> } {
  const t = useWebT();
  const [feedback, setFeedback] = useState<CopyFeedback>(null);
  const press = useRef(0);
  const copy = async (value: string, copiedText: string) => {
    const mine = ++press.current;
    setFeedback(null);
    const ok = await copySlackText(value);
    if (press.current !== mine) return;
    setFeedback(ok ? { tone: "ok", text: copiedText } : { tone: "error", text: t("settings.slack.copy.failed") });
  };
  return { feedback, copy };
}

export function CopyFeedbackLine({ feedback, dataKey = "data-slack-copy-feedback" }: { readonly feedback: CopyFeedback; readonly dataKey?: string }) {
  if (!feedback) return null;
  return (
    <div role={feedback.tone === "error" ? "alert" : "status"} {...{ [dataKey]: "" }} style={text(12, feedback.tone === "error" ? DANGER : MUTED)}>
      {feedback.text}
    </div>
  );
}

const PRESET_COPY: Readonly<Record<SlackManifestPreset, { readonly label: "settings.slack.manifest.recommended" | "settings.slack.manifest.minimal"; readonly hint: "settings.slack.manifest.recommendedHint" | "settings.slack.manifest.minimalHint" }>> = {
  recommended: { label: "settings.slack.manifest.recommended", hint: "settings.slack.manifest.recommendedHint" },
  minimal: { label: "settings.slack.manifest.minimal", hint: "settings.slack.manifest.minimalHint" },
};

/** Preset, app name, Create Slack App (Slack's prefilled create link) with Copy YAML / Copy JSON beside it, and the YAML. */
/** `toolOptIns`: the Slack tool opt-ins whose scopes the manifest asks for (Agent tools). */
export function SlackManifestPanel({ idPrefix, toolOptIns }: { readonly idPrefix: string; readonly toolOptIns?: SlackManifestToolOptIns | null | undefined }) {
  const t = useWebT();
  const [preset, setPreset] = useState<SlackManifestPreset>("recommended");
  const [appName, setAppName] = useState("");
  const [previewOpen, setPreviewOpen] = useState(false);
  const { feedback, copy } = useSlackCopy();
  const bundle = slackManifestBundle(preset, appName, toolOptIns);
  return (
    <div data-slack-manifest="" style={colGap(10)}>
      <div style={colGap(6)}>
        <div role="radiogroup" aria-label={t("settings.slack.manifest.presetAria")} className="goat2-segmented" style={{ alignSelf: "flex-start", flexWrap: "wrap" }}>
          {SLACK_MANIFEST_PRESETS.map((option) => (
            <button
              key={option} type="button" role="radio" aria-checked={preset === option}
              data-slack-manifest-preset={option} onClick={() => setPreset(option)}
              className="goat2-segment"
            >
              {t(PRESET_COPY[option].label)}
            </button>
          ))}
        </div>
        <div style={text(12, MUTED)}>{t(PRESET_COPY[preset].hint)}</div>
      </div>
      <div style={{ ...colGap(4), maxWidth: 320 }}>
        <label htmlFor={idPrefix + "-slack-app-name"} style={text(12, INK, 500)}>{t("settings.slack.manifest.appName")}</label>
        <input
          id={idPrefix + "-slack-app-name"} type="text" aria-label={t("settings.slack.manifest.appNameAria")}
          placeholder={DEFAULT_SLACK_APP_NAME} maxLength={SLACK_APP_NAME_MAX_LENGTH} value={appName}
          onChange={(e) => setAppName(e.target.value)} style={inputStyle(false)}
        />
      </div>
      <div style={rowCenter}>
        <a
          data-slack-create-app="" href={bundle.createUrl} target="_blank" rel="noopener noreferrer"
          aria-label={t("settings.slack.manifest.createAria")} style={primaryLinkStyle}
        >
          {t("settings.slack.manifest.create")}
        </a>
        <ActionButton onClick={() => void copy(bundle.yaml, t("settings.slack.copy.copiedYaml"))} data={{ "data-slack-copy": "yaml" }}>
          {t("settings.slack.manifest.copyYaml")}
        </ActionButton>
        <ActionButton onClick={() => void copy(bundle.json, t("settings.slack.copy.copiedJson"))} data={{ "data-slack-copy": "json" }}>
          {t("settings.slack.manifest.copyJson")}
        </ActionButton>
      </div>
      <CopyFeedbackLine feedback={feedback} />
      <div data-slack-manifest-fallback="" style={text(12, bundle.urlTooLong ? INK : FAINT)}>
        {t(bundle.urlTooLong ? "settings.slack.manifest.longUrl" : "settings.slack.manifest.fallback")}
      </div>
      <div style={colGap(8)}>
        <button type="button" aria-expanded={previewOpen} data-slack-manifest-preview-toggle="" onClick={() => setPreviewOpen((o) => !o)} style={disclosureBtnStyle}>
          <Chevron open={previewOpen} />
          <span>{t(previewOpen ? "settings.slack.manifest.hidePreview" : "settings.slack.manifest.showPreview")}</span>
        </button>
        {previewOpen ? (
          <pre
            data-slack-manifest-preview="" tabIndex={0}
            style={{ margin: 0, maxHeight: 280, overflow: "auto", padding: "10px 12px", borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "var(--surface-code-well)", fontFamily: MONO, fontSize: 12, lineHeight: "18px", color: INK, whiteSpace: "pre" }}
          >
            {bundle.yaml}
          </pre>
        ) : null}
      </div>
    </div>
  );
}

/** Searchable #channel pills from the host's channel list; the caller keeps the manual ID input beside it. */
export function SlackChannelPicker({ kind, channels, excludeIds, disabled, onPick }: {
  readonly kind: "allowlist" | "binding" | "history";
  readonly channels: ReadonlyArray<SlackChannelOption>;
  readonly excludeIds: ReadonlyArray<string>;
  readonly disabled: boolean;
  readonly onPick: (channelId: string) => void;
}) {
  const t = useWebT();
  const [query, setQuery] = useState("");
  const matches = filterSlackChannelOptions(channels, query, excludeIds);
  return (
    <div data-slack-channel-picker={kind} style={colGap(8)}>
      <input
        type="search" aria-label={t("settings.slack.channelPicker.searchAria")} placeholder={t("settings.slack.channelPicker.placeholder")}
        disabled={disabled} value={query} onChange={(e) => setQuery(e.target.value)} style={inputStyle(disabled)}
      />
      {matches.length > 0 ? (
        <div role="list" style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
          {matches.map((channel) => (
            <div role="listitem" key={channel.id}>
              <button
                type="button" disabled={disabled} data-slack-channel-option={channel.id}
                aria-label={t("settings.slack.channelPicker.pickAria", { name: channel.name })}
                onClick={() => onPick(channel.id)}
                style={{ ...choicePillStyle(false, disabled), display: "inline-flex", alignItems: "center", gap: 6, padding: "4px 10px", ...text(12, INK, 500) }}
              >
                <span>{"#" + channel.name}</span>
                {channel.isPrivate ? <span style={pillStyle("neutral")}>{t("settings.slack.channelPicker.private")}</span> : null}
                {!channel.isMember ? <span style={text(12, MUTED)}>{t("settings.slack.channelPicker.notMember")}</span> : null}
              </button>
            </div>
          ))}
        </div>
      ) : (
        <div style={text(12, FAINT)}>{t("settings.slack.channelPicker.noMatch")}</div>
      )}
    </div>
  );
}

const CHECK_GLYPH: Readonly<Record<SlackCheckState, string>> = { ok: "✓", pending: "…", error: "!", idle: "○" };
const CHECK_LABEL = {
  ok: "settings.slack.setup.check.state.ok",
  pending: "settings.slack.setup.check.state.pending",
  error: "settings.slack.setup.check.state.error",
  idle: "settings.slack.setup.check.state.idle",
} as const;

export function SetupCheckRow({ kind, title, check }: { readonly kind: "identity" | "socket"; readonly title: string; readonly check: SlackSetupCheck }) {
  const t = useWebT();
  const tone = check.state === "error" ? DANGER : INK;
  return (
    <div data-slack-check={kind} data-check-state={check.state} style={{ display: "flex", alignItems: "flex-start", gap: 10 }}>
      <span
        role="img" aria-label={t(CHECK_LABEL[check.state])}
        style={{ width: 18, height: 18, flexShrink: 0, borderRadius: 99, display: "inline-flex", alignItems: "center", justifyContent: "center",
          border: "1px solid " + (check.state === "ok" ? INK : BORDER_STRONG), backgroundColor: check.state === "ok" ? SURFACE_MUTED : SURFACE, ...text(12, tone, 600) }}
      >
        {CHECK_GLYPH[check.state]}
      </span>
      <span style={{ ...colGap(2), minWidth: 0 }}>
        <span style={text(13, INK, 500)}>{title}</span>
        <span role={check.state === "error" ? "alert" : undefined} style={text(12, check.state === "error" ? DANGER : MUTED)}>{check.text}</span>
      </span>
    </div>
  );
}

/** The one-time code with its DM command and a one-click copy of "link CODE". */
export function LinkCommandCopy({ command }: { readonly command: string }) {
  const t = useWebT();
  const { feedback, copy } = useSlackCopy();
  return (
    <div style={colGap(4)}>
      <div style={rowCenter}>
        <code style={{ ...codeChipStyle, fontSize: 13, padding: "3px 8px" }}>{command}</code>
        <ActionButton
          onClick={() => void copy(command, t("settings.slack.copy.copiedLink"))}
          label={t("settings.slack.setup.copyLinkAria")}
          data={{ "data-slack-copy-link-command": "" }}
        >
          {t("settings.slack.setup.copyLink", { command })}
        </ActionButton>
      </div>
      <CopyFeedbackLine feedback={feedback} dataKey="data-slack-copy-link-feedback" />
    </div>
  );
}

