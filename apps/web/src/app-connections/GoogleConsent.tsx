// The question before Google content goes to an AI, with the owner's final wording (2026-12-23). The iOS and Android apps
// ask the same. Leaving the page or closing the dialog agrees to nothing.
import { useId, useState, useSyncExternalStore, type ReactNode } from "react";
import { Button } from "../components/ui/button.tsx";
import { Checkbox } from "../components/ui/checkbox.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useProviderEntries } from "../providers/context.tsx";
import { attestPaidGeminiKey, useConnectorsSnapshot } from "../settings/connectors/connectorsStore.ts";
import { agreedFingerprint, aiTransfer, asksBeforeSignIn, hostAiTransfer, needsNewAgreement, subscribeAgreement, type AiBlockReason, type AiTransfer } from "./aiTransfer.ts";
import { recordUrl, type AppEntry } from "./appConnectionsModel.ts";
import { googleAppOf } from "./googleApps.ts";
import { openLink } from "./openLink.ts";

/** GOAT's privacy policy, with what Google's Limited Use rules ask an app to say. */
export const PRIVACY_POLICY_URL = "https://trygoat.ai/privacy-policy";

/** The AI the main bot answers with now, and whether the person agreed to that one for this app. */
export function useGoogleAi(appId: string): { readonly ai: AiTransfer; readonly askAgain: boolean; readonly askFirst: boolean } {
  const main = useHostSelector((s) => Object.values(s.state.bots).find((bot) => bot.role === "main") ?? null, Object.is);
  const host = hostAiTransfer(useConnectorsSnapshot(null, true).data, main?.botId ?? null, main?.defaultModelSelection?.instanceId ?? null);
  const ai = aiTransfer(host, main?.defaultModelSelection, useProviderEntries());
  const readAgreed = () => agreedFingerprint(appId);
  const agreed = useSyncExternalStore(subscribeAgreement, readAgreed, readAgreed);
  return { ai, askAgain: needsNewAgreement(ai, agreed), askFirst: asksBeforeSignIn(ai, agreed) };
}

const CONTENT: Readonly<Record<string, WebTranslationKey>> = {
  "google-calendar": "appConnections.google.contentCalendar",
  "gmail": "appConnections.google.contentMail",
};

const BLOCKED: Readonly<Record<AiBlockReason, WebTranslationKey>> = {
  free_gemini: "appConnections.google.geminiApi",
  antigravity_personal: "appConnections.google.blockedAntigravity",
  provider_policy: "appConnections.google.blockedPolicy",
  gemini_key_possible: "appConnections.google.blockedKey",
  unknown: "appConnections.google.blockedUnknown",
};

/** Korean marks "to" on the name itself, and which form fits depends on its last sound. */
const KOREAN_TO: Readonly<Record<string, string>> = { OpenAI: "OpenAI로", Anthropic: "Anthropic으로", Google: "Google로", xAI: "xAI로", Cursor: "Cursor로" };

/** Only the person can say a Gemini key is paid. The host keeps that for this exact key, and the transfer question follows. */
function PaidKey({ provider, fingerprint, disabled }: { readonly provider: string; readonly fingerprint: string; readonly disabled: boolean }) {
  const t = useWebT();
  const boxId = useId();
  const [checked, setChecked] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);
  const save = () => {
    setSaving(true);
    setFailed(false);
    void attestPaidGeminiKey(provider, fingerprint, true).then((result) => setFailed(!result.ok)).finally(() => setSaving(false));
  };
  return (
    <div className="ac-block" data-app-paid-key="">
      <h3 className="ac-block-title">{t("appConnections.google.paidTitle")}</h3>
      <p className="ac-block-body">{t("appConnections.google.paidBody")}</p>
      <label className="ac-consent-check" htmlFor={boxId}>
        <Checkbox id={boxId} checked={checked} data-app-paid-key-check="" onCheckedChange={(value) => setChecked(value === true)} />
        <span>{t("appConnections.google.paidAgree")}</span>
      </label>
      {failed ? <p className="ac-field-error" role="alert">{t("appConnections.google.paidFailed")}</p> : null}
      <div className="ac-block-actions">
        <Button variant="outline" disabled={disabled || saving || !checked} data-app-paid-key-save="" onClick={save}>{t("appConnections.action.review")}</Button>
      </div>
    </div>
  );
}

interface GoogleConsentProps {
  readonly entry: AppEntry;
  readonly ai: AiTransfer;
  readonly disabled: boolean;
  /** The words on the agreeing button. */
  readonly agreeLabel: WebTranslationKey;
  readonly onAgree: () => void;
  readonly onCancel: () => void;
  readonly onSwitchAi: () => void;
  /** Fields the person fills before agreeing (their own Google client). */
  readonly children?: ReactNode;
}

/** A new AI, account or plan is a new question: the tick given for the last one does not carry over. */
export function GoogleConsent(props: GoogleConsentProps) {
  return <Question key={[props.ai.rule, props.ai.fingerprint, props.ai.name].join("|")} {...props} />;
}

function Question({ entry, ai, disabled, agreeLabel, onAgree, onCancel, onSwitchAi, children }: GoogleConsentProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const boxId = useId();
  const [checked, setChecked] = useState(false);
  if (ai.blocked !== null) {
    return (
      <section className="ac-consent" data-app-ai-blocked={ai.blocked}>
        <p className="ac-info" role="status">{t(BLOCKED[ai.blocked], { name: ai.name ?? t("appConnections.google.yourAi") })}</p>
        <div className="ac-block-actions">
          <Button data-app-switch-ai="" onClick={onSwitchAi}>{t("appConnections.google.switchAi")}</Button>
          <Button variant="outline" data-app-later="" onClick={onCancel}>{t("appConnections.back")}</Button>
        </div>
        {ai.paidKeyProvider !== null && ai.fingerprint !== null ? <PaidKey provider={ai.paidKeyProvider} fingerprint={ai.fingerprint} disabled={disabled} /> : null}
      </section>
    );
  }
  const name = ai.name ?? t("appConnections.google.yourAi");
  const company = ai.company ?? name;
  // The address decides what is sent, whatever name the server was saved under.
  const app = googleAppOf("", entry.record && recordUrl(entry.record)) ?? entry.presetId;
  const vars = { content: t(CONTENT[app] ?? "appConnections.google.contentFiles"), company: locale === "ko" ? KOREAN_TO[company] ?? company + "(으)로" : company };
  return (
    <>
      {children}
      <section className="ac-consent" data-app-consent={ai.rule}>
        {ai.rule !== "local" ? (
          <>
            <h3 className="ac-block-title">{t("appConnections.google.title", { name })}</h3>
            <p className="ac-block-body">{t(ai.rule === "personal" ? "appConnections.google.personal" : "appConnections.google.commercial", vars)}</p>
          </>
        ) : null}
        {ai.rule === "personal" ? (
          <label className="ac-consent-check" htmlFor={boxId}>
            <Checkbox id={boxId} checked={checked} data-app-consent-check="" onCheckedChange={(value) => setChecked(value === true)} />
            <span>{t("appConnections.google.agree")}</span>
          </label>
        ) : null}
        <div className="ac-block-actions">
          {ai.rule === "personal" && ai.trainingHelpUrl !== null ? (
            <Button variant="outline" data-app-training-help="" onClick={() => openLink(ai.trainingHelpUrl ?? "")}>{t("appConnections.google.howTo")}</Button>
          ) : null}
          <Button variant="outline" data-app-later="" onClick={onCancel}>{t("appConnections.action.cancel")}</Button>
          <Button disabled={disabled || (ai.rule === "personal" && !checked)} data-app-primary="" onClick={onAgree}>
            {t(ai.rule === "local" ? "appConnections.action.connect" : agreeLabel)}
          </Button>
        </div>
        <button type="button" className="ac-link" data-app-privacy-policy="" onClick={() => openLink(PRIVACY_POLICY_URL)}>{t("appConnections.google.policy")}</button>
      </section>
    </>
  );
}
