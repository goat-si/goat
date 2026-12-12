// The main bot's purpose as the person reads it. A new main bot's purpose is written by the host in English
// ("Your main bot", crates/goat2-host-core/src/bot/registry.rs) and stored with the bot, so every language saw that
// English line (#5620). Read-only views show the localized default for exactly that stored text on the main bot;
// edit forms and saved data keep the stored string, so no profile is rewritten. A person who typed exactly the same
// English line also sees the localized default.
import type { WebTranslationKey } from "../i18n/index.ts";

/** The purpose the host gives a main bot it creates (koreanShell.test.tsx pins it to registry.rs). */
export const HOST_DEFAULT_MAIN_BOT_PURPOSE = "Your main bot";

export function displayBotPurpose(
  bot: { readonly purpose: string; readonly role?: string | null | undefined },
  translate: (key: WebTranslationKey) => string,
): string {
  const purpose = bot.purpose.trim();
  return bot.role === "main" && purpose === HOST_DEFAULT_MAIN_BOT_PURPOSE ? translate("botHome.mainBotPurpose") : purpose;
}
