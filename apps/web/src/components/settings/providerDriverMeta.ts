import {
  AntigravitySettings,
  ClaudeSettings,
  CodexSettings,
  ProviderDriverKind,
} from "@goat2/contracts";
import { acpRegistryClient } from "~/runtime-overrides/provider-acp-registry/client.ts";
import { makeProviderClientRegistry } from "~/runtime-overrides/provider-core/client.ts";
import { cursorClient, cursorCloudClient } from "~/runtime-overrides/provider-cursor/client.ts";
import { devinCloudClient } from "~/runtime-overrides/provider-devin-cloud/client.ts";
import { claudeCloudClient } from "~/runtime-overrides/provider-claude-cloud/client.ts";
import { fxClient } from "~/runtime-overrides/provider-fx/client.ts";
import { grokClient } from "~/runtime-overrides/provider-grok/client.ts";
import { museClient } from "~/runtime-overrides/provider-muse/client.ts";
import { openCodeClient } from "~/runtime-overrides/provider-opencode/client.ts";
import { piClient } from "~/runtime-overrides/provider-pi/client.ts";
import { omoClient } from "~/runtime-overrides/provider-pi/omoClient.ts";

export const providerClients = makeProviderClientRegistry([
  {
    driverKind: ProviderDriverKind.make("codex"),
    label: "Codex",
    acpRegistryAgentIds: ["codex-acp"],
    settingsSchema: CodexSettings,
  },
  {
    driverKind: ProviderDriverKind.make("claudeAgent"),
    label: "Claude",
    acpRegistryAgentIds: ["claude-acp"],
    settingsSchema: ClaudeSettings,
  },
  cursorClient,
  cursorCloudClient,
  claudeCloudClient,
  grokClient,
  fxClient,
  openCodeClient,
  {
    driverKind: ProviderDriverKind.make("antigravity"),
    label: "Antigravity",
    acpRegistryAgentIds: ["antigravity-acp"],
    settingsSchema: AntigravitySettings,
  },
  museClient,
  piClient,
  omoClient,
  acpRegistryClient,
  devinCloudClient,
]);
