import { ProviderDriverKind } from "@goat/contracts";
import { museClient as museClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "@goat/provider-core/client";
import { MuseSettings } from "./settings.ts";

export const museClient = defineProviderClient({ ...museClientMeta, driverKind: ProviderDriverKind.make(museClientMeta.driverKind), settingsSchema: MuseSettings });
