import { ProviderDriverKind } from "@goat2/contracts";
import { claudeCloudClient as claudeCloudClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "~/runtime-overrides/provider-core/client.ts";
import { ClaudeCloudSettings } from "@goat2/contracts";

export const claudeCloudClient = defineProviderClient({ ...claudeCloudClientMeta, driverKind: ProviderDriverKind.make(claudeCloudClientMeta.driverKind), settingsSchema: ClaudeCloudSettings });
