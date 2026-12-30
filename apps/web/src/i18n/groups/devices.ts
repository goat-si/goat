import { registerWebStrings } from "../index.ts";
import ns_settings_deviceSettings from "../translations/en/settings.deviceSettings.json";
import ns_deviceAuth from "../translations/en/deviceAuth.json";
import ns_deviceUi from "../translations/en/deviceUi.json";

registerWebStrings({ ...ns_settings_deviceSettings, ...ns_deviceAuth, ...ns_deviceUi });
