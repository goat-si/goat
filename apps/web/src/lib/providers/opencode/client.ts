import { ProviderDriverKind } from "@goat2/contracts";
import { openCodeClient as openCodeClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/lib/providers/core/client.ts";
import { OpenCodeSettings } from "./settings.ts";

export const openCodeClient = defineProviderClient({ ...openCodeClientMeta, driverKind: ProviderDriverKind.make(openCodeClientMeta.driverKind), settingsSchema: OpenCodeSettings });
