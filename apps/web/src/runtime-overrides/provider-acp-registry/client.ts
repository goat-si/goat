import { ProviderDriverKind } from "@goat2/contracts";
import { acpRegistryClient as acpRegistryClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { AcpRegistrySettings } from "./settings.ts";

export const acpRegistryClient = defineProviderClient({ ...acpRegistryClientMeta, driverKind: ProviderDriverKind.make(acpRegistryClientMeta.driverKind), settingsSchema: AcpRegistrySettings });
