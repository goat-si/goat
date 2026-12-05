// Settings > Channels > Slack while setup is unfinished: three steps for a self-hosted Slack app.
// 1 Create the app from the manifest, 2 paste the Bot Token and App-Level Token (prefix auto-detect, one-click move),
// 3 confirm the bot's identity and the Socket Mode connection from what the host reports, then link a Slack account.
// The step list says exactly what happens in Slack; nothing here promises a time or a click count.
import type { ReactNode } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Chevron, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  ActionButton,
  CredentialField,
  LinkCommandCopy,
  SetupCheckRow,
  SlackManifestPanel,
  TokenCheckNotice,
  withNode,
} from "./SlackSetupParts.tsx";
import { slackLinkCommand, type SlackTokenField } from "./slackManifest.ts";
import type {
  RevealState,
  SlackConnectionConfig,
  SlackLinkCodeResult,
  SlackSetupCheck,
  SlackSetupStep,
  TypedCredentials,
} from "./slackSettingsModel.ts";
import {
  BORDER, BORDER_STRONG, DANGER, DANGER_BORDER, SURFACE, SURFACE_MUTED, boxStyle, cardStyle, codeChipStyle, colGap,
  disclosureBtnStyle, rowBetween, rowCenter,
} from "./slackSettingsStyles.ts";

export interface SlackSetupWizardProps {
  readonly idPrefix: string;
  readonly step: SlackSetupStep;
  /** Tokens are saved: Steps 1 and 2 are done and Step 3 ends with Finish. */
  readonly connected: boolean;
  readonly config: SlackConnectionConfig | null;
  readonly onStep: (step: SlackSetupStep) => void;
  readonly creds: TypedCredentials;
  readonly revealed: RevealState;
  readonly busy: boolean;
  readonly saving: boolean;
  readonly onCred: (field: keyof TypedCredentials, value: string) => void;
  readonly onToggleReveal: (field: keyof TypedCredentials) => void;
  readonly onSwap: (field: SlackTokenField) => void;
  readonly tokenMoved: string | null;
  readonly advancedOpen: boolean;
  readonly onToggleAdvanced: () => void;
  readonly connectError: string | null;
  readonly onConnect: () => void;
  readonly checks: { readonly identity: SlackSetupCheck; readonly socket: SlackSetupCheck };
  readonly canCheckAgain: boolean;
  readonly checking: boolean;
  readonly checkFeedback: { readonly tone: "neutral" | "error"; readonly text: string } | null;
  readonly onCheckAgain: () => void;
  readonly linkCode: SlackLinkCodeResult | null;
  readonly canGenerateLinkCode: boolean;
  readonly generatingLinkCode: boolean;
  readonly linkCodeError: string | null;
  readonly onGenerateLinkCode: () => void;
  readonly onFinish: () => void;
}

const STEP_TITLES: Readonly<Record<SlackSetupStep, WebTranslationKey>> = {
  1: "settings.slack.setup.step1.title",
  2: "settings.slack.setup.step2.title",
  3: "settings.slack.setup.step3.title",
};

function StepFrame({ n, current, state, onOpen, children }: {
  readonly n: SlackSetupStep;
  readonly current: boolean;
  readonly state: "done" | "current" | "upcoming";
  readonly onOpen: (() => void) | null;
  readonly children: ReactNode;
}) {
  const t = useWebT();
  const badge = (
    <span
      aria-hidden="true"
      style={{
        width: 22, height: 22, flexShrink: 0, borderRadius: 99, display: "inline-flex", alignItems: "center", justifyContent: "center",
        border: "1px solid " + (state === "upcoming" ? BORDER_STRONG : INK),
        backgroundColor: state === "done" ? SURFACE_MUTED : SURFACE,
        ...text(12, state === "upcoming" ? MUTED : INK, 600),
      }}
    >
      {state === "done" ? "✓" : n}
    </span>
  );
  const title = <span style={text(14, state === "upcoming" ? MUTED : INK, current ? 600 : 500)}>{t(STEP_TITLES[n])}</span>;
  return (
    <section
      data-slack-setup-step={String(n)} data-step-state={state} aria-current={current ? "step" : undefined}
      style={{ ...colGap(12), paddingBlock: 14, borderTop: n === 1 ? undefined : "1px solid " + LINE }}
    >
      <div style={rowBetween}>
        {onOpen ? (
          <button type="button" aria-expanded={current} onClick={onOpen} style={{ ...disclosureBtnStyle, gap: 10 }}>
            {badge}
            {title}
          </button>
        ) : (
          <div style={{ display: "inline-flex", alignItems: "center", gap: 10 }}>{badge}{title}</div>
        )}
        {state === "done" ? <span style={text(12, MUTED)}>{t("settings.slack.setup.stepDone")}</span> : null}
      </div>
      {current ? <div style={{ ...colGap(12), paddingLeft: 32 }}>{children}</div> : null}
    </section>
  );
}

export function SlackSetupWizard(p: SlackSetupWizardProps) {
  const t = useWebT();
  const step: SlackSetupStep = p.connected ? 3 : p.step;
  const stateOf = (n: SlackSetupStep): "done" | "current" | "upcoming" => (n < step ? "done" : n === step ? "current" : "upcoming");
  const code = (value: string) => <code style={codeChipStyle}>{value}</code>;
  const linkCommand = p.linkCode ? slackLinkCommand(p.linkCode.code) : null;

  return (
    <section
      aria-label={t("settings.slack.setup.aria")}
      data-slack-setup-wizard=""
      {...(p.connected ? {} : { "data-slack-empty-onboarding": "" })}
      style={{ ...cardStyle, gap: 0, marginBottom: 14, backgroundColor: SURFACE }}
    >
      <div style={{ ...rowBetween, paddingBottom: 6 }}>
        <div style={colGap(4)}>
          <div style={text(15, INK, 600)}>{t("settings.slack.setup.title")}</div>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{t("settings.slack.setup.intro")}</p>
        </div>
        {!p.connected && step === 1 ? (
          <button type="button" data-slack-setup-skip="" onClick={() => p.onStep(2)} style={{ ...disclosureBtnStyle, textDecoration: "underline", ...text(13, INK, 500) }}>
            {t("settings.slack.setup.skip")}
          </button>
        ) : null}
      </div>

      <StepFrame n={1} current={step === 1} state={stateOf(1)} onOpen={p.connected || step === 1 ? null : () => p.onStep(1)}>
        <SlackManifestPanel idPrefix={p.idPrefix + "-setup"} />
        <ol data-slack-setup-howto="" style={{ margin: 0, paddingLeft: 18, ...colGap(6), ...text(12, MUTED) }}>
          <li>{t("settings.slack.setup.howto.create")}</li>
          <li>{t("settings.slack.setup.howto.install")}</li>
          <li>{withNode(t("settings.slack.setup.howto.appToken"), "scope", code("connections:write"))}</li>
          <li>{withNode(t("settings.slack.setup.howto.connect"), "command", code("link <CODE>"))}</li>
        </ol>
        <div>
          <ActionButton onClick={() => p.onStep(2)} data={{ "data-slack-setup-next": "" }}>{t("settings.slack.setup.next")}</ActionButton>
        </div>
      </StepFrame>

      <StepFrame n={2} current={step === 2} state={stateOf(2)} onOpen={p.connected || step === 2 || step === 1 ? null : () => p.onStep(2)}>
        <CredentialField
          id={p.idPrefix + "-setup-bot-token"} fieldKey="botToken" label={t("settings.slack.credentials.botToken.label")}
          description={t("settings.slack.setup.botTokenWhere")} stored={p.config?.hasBotToken === true} placeholder="xoxb-..."
          value={p.creds.botToken} revealed={p.revealed.botToken} disabled={p.busy}
          onChange={(v) => p.onCred("botToken", v)} onToggleReveal={() => p.onToggleReveal("botToken")}
        />
        <TokenCheckNotice field="botToken" value={p.creds.botToken} disabled={p.busy} onSwap={() => p.onSwap("botToken")} />
        <CredentialField
          id={p.idPrefix + "-setup-app-token"} fieldKey="appToken" label={t("settings.slack.credentials.appToken.label")}
          description={t("settings.slack.setup.appTokenWhere")} stored={p.config?.hasAppToken === true} placeholder="xapp-..."
          value={p.creds.appToken} revealed={p.revealed.appToken} disabled={p.busy}
          onChange={(v) => p.onCred("appToken", v)} onToggleReveal={() => p.onToggleReveal("appToken")}
        />
        <TokenCheckNotice field="appToken" value={p.creds.appToken} disabled={p.busy} onSwap={() => p.onSwap("appToken")} />
        {p.tokenMoved ? <div role="status" data-slack-token-moved="" style={text(12, MUTED)}>{p.tokenMoved}</div> : null}
        <div style={{ borderTop: "1px solid " + LINE, paddingTop: 10, ...colGap(10) }}>
          <div style={rowBetween}>
            <button type="button" aria-expanded={p.advancedOpen} data-slack-advanced="" onClick={p.onToggleAdvanced} style={disclosureBtnStyle}>
              <Chevron open={p.advancedOpen} />
              <span>{t("settings.slack.setup.advanced")}</span>
            </button>
            <span style={text(11, FAINT)}>{t("settings.slack.setup.advancedHint")}</span>
          </div>
          {p.advancedOpen ? (
            <CredentialField
              id={p.idPrefix + "-setup-signing-secret"} fieldKey="signingSecret" label={t("settings.slack.credentials.signingSecret.label")}
              description={t("settings.slack.credentials.signingSecret.description")} stored={p.config?.hasSigningSecret === true}
              placeholder={t("settings.slack.credentials.signingSecret.placeholder")} value={p.creds.signingSecret}
              revealed={p.revealed.signingSecret} disabled={p.busy}
              onChange={(v) => p.onCred("signingSecret", v)} onToggleReveal={() => p.onToggleReveal("signingSecret")}
            />
          ) : null}
        </div>
        {p.connectError ? (
          <div role="alert" data-slack-setup-error="" style={{ ...boxStyle(DANGER_BORDER), ...text(12, DANGER) }}>{p.connectError}</div>
        ) : null}
        <div style={rowCenter}>
          <ActionButton primary onClick={p.onConnect} disabled={p.busy} label={t("settings.slack.setup.connectAria")} data={{ "data-slack-setup-connect": "" }}>
            {p.saving ? t("settings.slack.setup.connecting") : t("settings.slack.setup.connect")}
          </ActionButton>
          <span style={text(12, MUTED)}>{t("settings.slack.setup.connectHint")}</span>
        </div>
      </StepFrame>

      <StepFrame n={3} current={step === 3} state={stateOf(3)} onOpen={null}>
        <div style={{ ...boxStyle(BORDER), ...colGap(10) }}>
          <SetupCheckRow kind="identity" title={t("settings.slack.setup.check.identityTitle")} check={p.checks.identity} />
          <SetupCheckRow kind="socket" title={t("settings.slack.setup.check.socketTitle")} check={p.checks.socket} />
          {p.canCheckAgain ? (
            <div style={rowCenter}>
              <ActionButton onClick={p.onCheckAgain} disabled={p.busy} label={t("settings.slack.setup.checkAgainAria")} data={{ "data-slack-setup-check-again": "" }}>
                {p.checking ? t("settings.slack.action.testing") : t("settings.slack.setup.checkAgain")}
              </ActionButton>
            </div>
          ) : null}
          {p.checkFeedback ? (
            <div role={p.checkFeedback.tone === "error" ? "alert" : "status"} style={text(12, p.checkFeedback.tone === "error" ? DANGER : MUTED)}>
              {p.checkFeedback.text}
            </div>
          ) : null}
        </div>
        <div style={colGap(8)}>
          <div style={text(13, MUTED)}>{withNode(t("settings.slack.setup.linkIntro"), "command", code("link <CODE>"))}</div>
          <div style={rowCenter}>
            <ActionButton
              primary={linkCommand === null} onClick={p.onGenerateLinkCode}
              disabled={p.busy || p.generatingLinkCode || !p.canGenerateLinkCode || p.config === null}
              label={t("settings.slack.linking.generateAria")} data={{ "data-slack-setup-generate": "" }}
            >
              {p.generatingLinkCode ? t("settings.slack.linking.generating") : t("settings.slack.setup.generate")}
            </ActionButton>
            {p.linkCode ? <span style={{ ...text(11, MUTED), fontVariantNumeric: "tabular-nums" }}>{t("settings.slack.linking.expires", { time: p.linkCode.expiresAt })}</span> : null}
          </div>
          {linkCommand ? <LinkCommandCopy command={linkCommand} /> : null}
          {p.linkCodeError ? <div role="alert" style={{ ...boxStyle(DANGER_BORDER), ...text(12, DANGER) }}>{p.linkCodeError}</div> : null}
        </div>
        {p.connected ? (
          <div style={{ ...rowBetween, borderTop: "1px solid " + BORDER, paddingTop: 12 }}>
            <span style={text(12, MUTED)}>{t("settings.slack.setup.finishHint")}</span>
            <ActionButton onClick={p.onFinish} label={t("settings.slack.setup.finishAria")} data={{ "data-slack-setup-finish": "" }}>
              {t("settings.slack.setup.finish")}
            </ActionButton>
          </div>
        ) : null}
      </StepFrame>
    </section>
  );
}

