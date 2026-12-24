// The model picker's "update the provider to use these models" notice in the interface language. The sentence comes from
// @goat2/client (shared/providerUpdateRequiredModels.ts), which other clients show in English, so it is read back into its
// parts here. providerUpdateNoticeText.test.ts compares it with the real sentences.
import "../../i18n/groups/composerView.ts";
import { type WebLocale, webT } from "../../i18n/index.ts";

const UPDATE = /^Update (.+) to (v\S+) or newer to use (.+)\.$/;
const HOMEBREW =
  /^Using (.+) requires (.+) (v\S+) or newer, but the claude-code Homebrew cask only has (v\S+)\. Switch to the claude-code@latest cask: (.+)$/;
const BLOCKED =
  /^Using (.+) requires (.+) (v\S+) or newer, but the newest this install can update to is (v\S+)\. Install .+ another way or wait for a newer release\.$/;

function modelList(names: string, locale: WebLocale): string {
  return new Intl.ListFormat(locale, { type: "conjunction" }).format(names.split(/, and | and |, /));
}

export function providerUpdateNoticeText(notice: string, locale: WebLocale): string {
  if (locale === "en") return notice;
  const update = UPDATE.exec(notice);
  if (update) {
    const [, provider = "", version = "", models = ""] = update;
    return webT("composerView.updateToUse", { provider, version, models: modelList(models, locale) }, locale);
  }
  const homebrew = HOMEBREW.exec(notice);
  if (homebrew) {
    const [, models = "", provider = "", version = "", latest = "", command = ""] = homebrew;
    return webT("composerView.updateHomebrew", { models: modelList(models, locale), provider, version, latest, command }, locale);
  }
  const blocked = BLOCKED.exec(notice);
  if (blocked) {
    const [, models = "", provider = "", version = "", latest = ""] = blocked;
    return webT("composerView.updateBlocked", { models: modelList(models, locale), provider, version, latest }, locale);
  }
  return notice;
}
