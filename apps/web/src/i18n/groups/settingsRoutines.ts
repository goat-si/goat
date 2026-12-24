// Lazy English catalog group "settingsRoutines" (../coreCatalog.ts): the strings of routines, in Settings and in a bot's
// overview. Importing this module registers them for t(); catalogGroups.test.ts proves every module that names one of these
// keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_settings_routines from "../translations/en/settings.routines.json";

registerWebStrings({ ...ns_settings_routines });
