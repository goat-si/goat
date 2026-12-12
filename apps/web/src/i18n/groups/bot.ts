// Lazy English catalog group "bot" (P14-4b, ../coreCatalog.ts): a bot's settings strings (Settings > Bots, the bot
// inspector, new bot, proactive drafts). Importing this module registers them for t(); catalogGroups.test.ts proves every
// module that names one of these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_settings_bot from "../translations/en/settings.bot.json";

registerWebStrings({ ...ns_settings_bot });
