import { ProviderDriverKind } from "@goat2/contracts";
import { grokClient as grokClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { GrokSettings } from "./settings.ts";

export const grokClient = defineProviderClient({ ...grokClientMeta, driverKind: ProviderDriverKind.make(grokClientMeta.driverKind), settingsSchema: GrokSettings });
