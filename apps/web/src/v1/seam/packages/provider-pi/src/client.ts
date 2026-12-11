import { ProviderDriverKind } from "@goat2/contracts";
import { piClient as piClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "@goat/provider-core/client";
import { PiSettings } from "./settings.ts";

export const piClient = defineProviderClient({ ...piClientMeta, driverKind: ProviderDriverKind.make(piClientMeta.driverKind), settingsSchema: PiSettings });
