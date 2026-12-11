import { ProviderDriverKind } from "@goat2/contracts";
import { fxClient as fxClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { FxSettings } from "./settings.ts";

export const fxClient = defineProviderClient({ ...fxClientMeta, driverKind: ProviderDriverKind.make(fxClientMeta.driverKind), settingsSchema: FxSettings });
