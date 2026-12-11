import { ProviderDriverKind } from "@goat2/contracts";
import { cursorClient as cursorClientMeta, cursorCloudClient as cursorCloudClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { CursorSettings, CursorCloudSettings } from "./settings.ts";

export const cursorClient = defineProviderClient({ ...cursorClientMeta, driverKind: ProviderDriverKind.make(cursorClientMeta.driverKind), settingsSchema: CursorSettings });
export const cursorCloudClient = defineProviderClient({ ...cursorCloudClientMeta, driverKind: ProviderDriverKind.make(cursorCloudClientMeta.driverKind), settingsSchema: CursorCloudSettings });
