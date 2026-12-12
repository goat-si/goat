// Lazy English catalog group "devices" (P14-4b, ../coreCatalog.ts): the device view, device settings and device sign-in
// strings. Importing this module registers them for t(); catalogGroups.test.ts proves every module that names one of
// these keys loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_settings_deviceSettings from "../translations/en/settings.deviceSettings.json";
import ns_deviceAuth from "../translations/en/deviceAuth.json";
import ns_deviceUi from "../translations/en/deviceUi.json";

registerWebStrings({ ...ns_settings_deviceSettings, ...ns_deviceAuth, ...ns_deviceUi });
