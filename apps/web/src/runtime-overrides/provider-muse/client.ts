import { ProviderDriverKind } from "@goat2/contracts";
import { museClient as museClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { MuseSettings } from "./settings.ts";

export const museClient = defineProviderClient({ ...museClientMeta, driverKind: ProviderDriverKind.make(museClientMeta.driverKind), settingsSchema: MuseSettings });
