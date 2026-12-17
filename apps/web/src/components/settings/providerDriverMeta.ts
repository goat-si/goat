import {
  AntigravitySettings,
  ClaudeSettings,
  CodexSettings,
  ProviderDriverKind,
} from "@goat2/contracts";
import { acpRegistryClient } from "~/lib/providers/acp-registry/client.ts";
import { makeProviderClientRegistry } from "~/lib/providers/core/client.ts";
import { cursorClient, cursorCloudClient } from "~/lib/providers/cursor/client.ts";
import { devinCloudClient } from "~/lib/providers/devin-cloud/client.ts";
import { claudeCloudClient } from "~/lib/providers/claude-cloud/client.ts";
import { fxClient } from "~/lib/providers/fx/client.ts";
import { grokClient } from "~/lib/providers/grok/client.ts";
import { museClient } from "~/lib/providers/muse/client.ts";
import { openCodeClient } from "~/lib/providers/opencode/client.ts";
import { piClient } from "~/lib/providers/pi/client.ts";
import { omoClient } from "~/lib/providers/pi/omoClient.ts";
import { mhcClient } from "~/lib/providers/pi/mhcClient.ts";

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
  mhcClient,
  acpRegistryClient,
  devinCloudClient,
]);
