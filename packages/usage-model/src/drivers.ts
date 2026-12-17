import {
  PROVIDER_DISPLAY_NAMES,
  ProviderDriverKind,
  type ServerProvider,
  type UsageProviderKind,
} from "@goat2/contracts";

export const PROVIDER_ORDER: readonly UsageProviderKind[] = [
  "codex",
  "claude",
  "grok",
  "cursor",
  "opencode",
  "antigravity",
  "pi",
  "omo",
  "muse",
];

export const PROVIDER_LABELS: Readonly<Record<UsageProviderKind, string>> = {
  codex: "Codex",
  claude: "Claude Code",
  grok: "Grok Build",
  cursor: "Cursor",
  opencode: "OpenCode",
  antigravity: "Antigravity",
  pi: "Pi",
  omo: "OmO",
  muse: "Muse Code",
};

export const PROVIDER_DRIVER_KINDS: Readonly<
  Record<UsageProviderKind, ServerProvider["driver"]>
> = {
  codex: ProviderDriverKind.make("codex"),
  claude: ProviderDriverKind.make("claudeAgent"),
  grok: ProviderDriverKind.make("grok"),
  cursor: ProviderDriverKind.make("cursor"),
  opencode: ProviderDriverKind.make("opencode"),
  antigravity: ProviderDriverKind.make("antigravity"),
  pi: ProviderDriverKind.make("pi"),
  omo: ProviderDriverKind.make("omo"),
  muse: ProviderDriverKind.make("muse"),
};

export const DRIVER_TO_USAGE_KIND: ReadonlyMap<string, UsageProviderKind> = new Map<
  string,
  UsageProviderKind
>([
  ["codex", "codex"],
  ["claudeAgent", "claude"],
  ["claude", "claude"],
  ["grok", "grok"],
  ["cursor", "cursor"],
  ["opencode", "opencode"],
  ["antigravity", "antigravity"],
  ["pi", "pi"],
  ["omo", "omo"],
  // mhc writes its sessions under ~/.omo/agent/sessions, which the ledger scans as OmO.
  ["mhc", "omo"],
  ["muse", "muse"],
]);

export const LIMIT_REPORTING_DRIVERS: ReadonlySet<string> = new Set([
  "codex",
  "claudeAgent",
  "claude",
  "antigravity",
  "grok",
  "cursor",
  "opencode",
]);

export function driverToUsageProviderKind(driver: string): UsageProviderKind | null {
  return DRIVER_TO_USAGE_KIND.get(driver) ?? null;
}

export function inferDriverFromInstanceId(instanceId: string): string {
  const lower = instanceId.toLowerCase();
  if (lower === "codex" || lower.startsWith("codex-") || lower.startsWith("codex:")) return "codex";
  if (lower === "claudeagent" || lower.startsWith("claude")) return "claudeAgent";
  if (lower === "antigravity" || lower.startsWith("antigravity")) return "antigravity";
  if (lower === "cursor" || lower.startsWith("cursor")) return "cursor";
  if (lower === "grok" || lower.startsWith("grok")) return "grok";
  if (lower === "opencode" || lower.startsWith("opencode")) return "opencode";
  if (lower === "pi" || lower.startsWith("pi-") || lower.startsWith("pi:")) return "pi";
  if (lower === "muse" || lower.startsWith("muse")) return "muse";
  if (lower === "omo" || lower.startsWith("omo")) return "omo";
  if (lower === "mhc" || lower.startsWith("mhc")) return "mhc";
  if (lower.startsWith("acp")) return "acpRegistry";
  return instanceId;
}

export function isLimitReportingDriver(driver: string): boolean {
  return LIMIT_REPORTING_DRIVERS.has(driver);
}

export function providerOrderRank(driver: string): number {
  const kind = driverToUsageProviderKind(driver);
  if (kind !== null) {
    const idx = PROVIDER_ORDER.indexOf(kind);
    if (idx >= 0) return idx;
  }
  return PROVIDER_ORDER.length + 1;
}

export function driverDisplayLabel(driver: string): string {
  const kind = driverToUsageProviderKind(driver);
  if (kind !== null) return PROVIDER_LABELS[kind];
  if (Object.hasOwn(PROVIDER_DISPLAY_NAMES, driver)) {
    const label = PROVIDER_DISPLAY_NAMES[driver as ServerProvider["driver"]];
    if (typeof label === "string" && label.length > 0) return label;
  }
  return driver;
}
