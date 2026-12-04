import type { useGT } from "gt-react";
import {
  AntigravitySettings,
  ClaudeSettings,
  CodexSettings,
  ProviderDriverKind,
} from "@goat/contracts";
import { acpRegistryClient } from "@goat/provider-acp-registry/client";
import { makeProviderClientRegistry } from "@goat/provider-core/client";
import { cursorClient, cursorCloudClient } from "@goat/provider-cursor/client";
import { devinCloudClient } from "@goat/provider-devin-cloud/client";
import { claudeCloudClient } from "@goat/provider-claude-cloud/client";
import { fxClient } from "@goat/provider-fx/client";
import { grokClient } from "@goat/provider-grok/client";
import { museClient } from "@goat/provider-muse/client";
import { openCodeClient } from "@goat/provider-opencode/client";
import { piClient } from "@goat/provider-pi/client";
import { omoClient } from "@goat/provider-pi/omo/client";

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

export function providerBadgeLabel(label: string, gt: ReturnType<typeof useGT>): string {
  switch (label) {
    case "Cloud":
      return gt("Cloud", { $context: "Provider hosted in the cloud" });
    case "Beta":
      return gt("Beta", { $context: "Provider in beta testing" });
    default:
      return label;
  }
}
