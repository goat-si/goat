// What the host says about an account's ability to take work (ServerProviderEntry.accountHealth): a word and a dot for the
// compact places, and a sentence with the end of the limit for the account's card.
import "../i18n/groups/providers.ts";
import { useWebT } from "../i18n/index.ts";
import { heldBack, isPaused, type AccountView } from "./accounts.ts";
import { openUrl } from "./providerInstance.ts";
import { resetNote } from "./UsageSection.tsx";
import { providerState, titleParts, type Dot } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

type Translate = ReturnType<typeof useWebT>;

const LIMITS: ReadonlySet<string> = new Set(["rate_limited", "quota_exhausted", "credits_protected"]);
const SENTENCE = {
  rate_limited: "providers.health.rateLimited",
  quota_exhausted: "providers.health.quotaExhausted",
  credits_protected: "providers.health.creditsProtected",
  needs_reauth: "providers.health.needsReauth",
  account_deactivated: "providers.health.accountDeactivated",
  org_disabled: "providers.health.orgDisabled",
  billing_refused: "providers.health.billingRefused",
} as const;
/** Limits of one model family, by the bucket the host names. */
const MODEL_FAMILY: Readonly<Record<string, string>> = { seven_day_opus: "Opus", seven_day_sonnet: "Sonnet", gemini: "Gemini" };

/** What keeps an account that is on from normal work besides its provider's own state (view.ts providerState); null when
 * that state says it all. */
export function heldStatus(t: Translate, e: ServerProviderEntry, view: AccountView, now: number): { readonly dot: Dot; readonly word: string } | null {
  if (!e.enabled) return null;
  if (isPaused(e, view)) return { dot: "grey", word: t("providers.account.paused") };
  const state = providerState(e);
  if (state.need !== "none" || state.busy !== null) return null;
  const health = e.accountHealth;
  if (health && heldBack(e, now)) {
    if (LIMITS.has(health.closedReason ?? "")) return { dot: "amber", word: t("providers.health.atLimit") };
    if (health.closedReason === "needs_reauth") return { dot: "needs", word: t("providers.state.needsSignIn") };
    // A resume the host has not listed yet still says paused.
    if (health.closedReason !== "paused") return { dot: "red", word: t("providers.state.unavailable") };
  }
  if (health?.status === "credits_active") return { dot: "amber", word: t("providers.health.onCredits") };
  return null;
}

/** An account's dot, and a word where something keeps it from normal work; null while its room says enough. */
export function accountStatus(t: Translate, e: ServerProviderEntry, view: AccountView, now: number): { readonly dot: Dot; readonly word: string | null } {
  if (!e.enabled) return { dot: "grey", word: t("providers.account.paused") };
  const held = heldStatus(t, e, view, now);
  if (held) return held;
  const state = providerState(e);
  return { dot: state.dot, word: state.need !== "none" || state.busy !== null ? state.word : null };
}

/** Why, until when, and where to appeal. Nothing for an account that works, is paused or is signed out: the card says so. */
export function AccountHealthNote({ e, entries, now }: { readonly e: ServerProviderEntry; readonly entries: ReadonlyArray<ServerProviderEntry>; readonly now: number }) {
  const t = useWebT();
  const health = e.accountHealth;
  if (!health) return null;
  const ends = health.cooldownUntil === undefined ? null : Date.parse(health.cooldownUntil);
  const over = ends !== null && ends <= now;
  const reason = health.closedReason ?? "";
  const twin = entries.find((x) => x.instanceId === health.duplicateOfInstanceId);
  let sentence: string | null = null;
  if (health.status === "credits_active") sentence = over ? null : t("providers.health.creditsActive");
  else if (heldBack(e, now) && reason !== "paused" && reason !== "signed_out" && reason !== "duplicate_login") {
    sentence = reason in SENTENCE ? t(SENTENCE[reason as keyof typeof SENTENCE]) : health.diagnosticReason ?? null;
  } else if (health.status === "open" && health.cooldownBucket !== undefined && !over) {
    const model = MODEL_FAMILY[health.cooldownBucket];
    sentence = model ? t("providers.health.modelLimit", { model }) : t("providers.health.someModelsLimit");
  }
  const appeal = health.appealUrl;
  if (sentence === null && !twin) return null;
  return (
    <div data-account-health={health.status}>
      {sentence ? <span>{[sentence, ends === null || over ? null : resetNote(t, ends, now)].filter(Boolean).join(" ")}</span> : null}
      {twin ? <span>{t("providers.health.duplicate", { account: titleParts(twin).account ?? twin.instanceId })}</span> : null}
      {sentence && appeal ? <button type="button" data-account-appeal="" onClick={() => openUrl(appeal)}>{t("providers.health.appeal")}</button> : null}
    </div>
  );
}
