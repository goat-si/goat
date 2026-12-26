// Lazy English catalog group "settings" (P14-4b, ../coreCatalog.ts): the Settings pages' own strings (pages, search index,
// passkeys, setup checklist). The few the first frame shows too are in common.json, which the entry has. Importing this module registers them for t(); catalogGroups.test.ts proves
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
import ns_settings_vaultFence from "../translations/en/settings.vaultFence.json";
import ns_settings_memory from "../translations/en/settings.memory.json";
import ns_settings_general from "../translations/en/settings.general.json";
import ns_settings_channels from "../translations/en/settings.channels.json";
import ns_settings_machines from "../translations/en/settings.machines.json";
import ns_settings_account from "../translations/en/settings.account.json";
import ns_settings_storage from "../translations/en/settings.storage.json";
import ns_settings_notifications from "../translations/en/settings.notifications.json";
import ns_settings_secrets from "../translations/en/settings.secrets.json";
import ns_settings_developer from "../translations/en/settings.developer.json";
import ns_settings_about from "../translations/en/settings.about.json";

registerWebStrings({ ...ns_settings_about, ...ns_settings_developer, ...ns_settings_secrets, ...ns_settings_notifications, ...ns_settings_storage, ...ns_settings_account, ...ns_settings_machines, ...ns_settings_channels, ...ns_settings_general, ...ns_settings_memory, ...ns_settings, ...ns_settings_appearance, ...ns_settings_control, ...ns_settings_computerUse, ...ns_settings_search, ...ns_settings_sourceControl, ...ns_passkeys, ...ns_setupChecklist, ...ns_settings_devices, ...ns_settings_permissions, ...ns_routines, ...ns_sourceControl, ...ns_settings_slack, ...ns_settings_voice, ...ns_settings_onePassword, ...ns_settings_vaultFence });
