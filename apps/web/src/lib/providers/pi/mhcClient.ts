import { ProviderDriverKind } from "@goat2/contracts";
import { mhcClient as metadata } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/lib/providers/core/client.ts";
import { MhcSettings } from "./mhcSettings.ts";
export const mhcClient = defineProviderClient({ ...metadata, driverKind: ProviderDriverKind.make(metadata.driverKind), settingsSchema: MhcSettings });
