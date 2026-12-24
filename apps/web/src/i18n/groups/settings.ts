// Lazy English catalog group "settings" (P14-4b, ../coreCatalog.ts): the Settings pages' own strings (pages, search index,
// passkeys, setup checklist). Importing this module registers them for t(); catalogGroups.test.ts proves
// every module that names one of these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_settings from "../translations/en/settings.json";
import ns_settings_appearance from "../translations/en/settings.appearance.json";
import ns_settings_control from "../translations/en/settings.control.json";
import ns_settings_computerUse from "../translations/en/settings.computerUse.json";
import ns_settings_search from "../translations/en/settings.search.json";
import ns_settings_sourceControl from "../translations/en/settings.sourceControl.json";
import ns_passkeys from "../translations/en/passkeys.json";
import ns_setupChecklist from "../translations/en/setupChecklist.json";
import ns_settings_devices from "../translations/en/settings.devices.json";
import ns_settings_permissions from "../translations/en/settings.permissions.json";
import ns_routines from "../translations/en/routines.json";
import ns_sourceControl from "../translations/en/sourceControl.json";
import ns_settings_slack from "../translations/en/settings.slack.json";
import ns_settings_voice from "../translations/en/settings.voice.json";
import ns_settings_onePassword from "../translations/en/settings.onePassword.json";

registerWebStrings({ ...ns_settings, ...ns_settings_appearance, ...ns_settings_control, ...ns_settings_computerUse, ...ns_settings_search, ...ns_settings_sourceControl, ...ns_passkeys, ...ns_setupChecklist, ...ns_settings_devices, ...ns_settings_permissions, ...ns_routines, ...ns_sourceControl, ...ns_settings_slack, ...ns_settings_voice, ...ns_settings_onePassword });
