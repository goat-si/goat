import { ProviderDriverKind } from "@goat2/contracts";
import { devinCloudClient as devinCloudClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "@goat/provider-core/client";
import { DevinCloudSettings } from "./settings.ts";

export const devinCloudClient = defineProviderClient({ ...devinCloudClientMeta, driverKind: ProviderDriverKind.make(devinCloudClientMeta.driverKind), settingsSchema: DevinCloudSettings });
