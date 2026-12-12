import { ProviderDriverKind } from "@goat2/contracts";
import { omoClient as metadata } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/lib/providers/core/client.ts";
import { OmoSettings } from "./omoSettings.ts";
export const omoClient = defineProviderClient({ ...metadata, driverKind: ProviderDriverKind.make(metadata.driverKind), settingsSchema: OmoSettings });
