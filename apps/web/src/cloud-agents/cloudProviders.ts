// Names and marks of the cloud providers. An id this version does not know still shows, under its own name.
import type { CloudAgentProviderIdKnown } from "@goat2/contracts-rs";

interface CloudProviderMeta {
  readonly label: string;
  /** The provider mark (@goat2/provider-icons) and the account kind Settings > Providers knows. */
  readonly driver: string;
}

const META: Readonly<Record<CloudAgentProviderIdKnown, CloudProviderMeta>> = {
  devinCloud: { label: "Devin", driver: "devinCloud" },
  grokCloud: { label: "Grok", driver: "grok" },
  codexCloud: { label: "Codex", driver: "codex" },
  claudeCloud: { label: "Claude", driver: "claudeAgent" },
  antigravityCloud: { label: "Antigravity", driver: "antigravity" },
  cursorCloud: { label: "Cursor", driver: "cursorCloud" },
};

/** The provider when this version can name it in a request. */
export function knownCloudProvider(id: string): CloudAgentProviderIdKnown | null {
  return Object.hasOwn(META, id) ? (id as CloudAgentProviderIdKnown) : null;
}

export function cloudProviderMeta(id: string): CloudProviderMeta {
  const known = knownCloudProvider(id);
  return known ? META[known] : { label: id, driver: id };
}
