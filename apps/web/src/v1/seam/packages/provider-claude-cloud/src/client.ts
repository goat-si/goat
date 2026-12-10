import { ProviderDriverKind } from "@goat/contracts";
import { claudeCloudClient as claudeCloudClientMeta } from "@goat2/client/provider-meta";
import { defineProviderClient } from "@goat/provider-core/client";
import { ClaudeCloudSettings } from "@goat/contracts";

export const claudeCloudClient = defineProviderClient({ ...claudeCloudClientMeta, driverKind: ProviderDriverKind.make(claudeCloudClientMeta.driverKind), settingsSchema: ClaudeCloudSettings });
