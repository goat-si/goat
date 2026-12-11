import { ProviderDriverKind } from "@goat2/contracts";
import { piClient as piClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { PiSettings } from "./settings.ts";

export const piClient = defineProviderClient({ ...piClientMeta, driverKind: ProviderDriverKind.make(piClientMeta.driverKind), settingsSchema: PiSettings });
