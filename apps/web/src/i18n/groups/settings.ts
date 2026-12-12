// Lazy English catalog group "settings" (P14-4b, ../coreCatalog.ts): the Settings pages' own strings (pages, search index,
// permissions, passkeys, setup checklist). Importing this module registers them for t(); catalogGroups.test.ts proves
// every module that names one of these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_settings from "../translations/en/settings.json";
import ns_settings_computerUse from "../translations/en/settings.computerUse.json";
import ns_settings_permissions from "../translations/en/settings.permissions.json";
import ns_settings_search from "../translations/en/settings.search.json";
import ns_settings_sourceControl from "../translations/en/settings.sourceControl.json";
import ns_passkeys from "../translations/en/passkeys.json";
import ns_setupChecklist from "../translations/en/setupChecklist.json";

registerWebStrings({ ...ns_settings, ...ns_settings_computerUse, ...ns_settings_permissions, ...ns_settings_search, ...ns_settings_sourceControl, ...ns_passkeys, ...ns_setupChecklist });
