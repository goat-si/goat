import { ProviderDriverKind } from "@goat2/contracts";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon.tsx";
import type { JobClient } from "./model.ts";

/** The origin client's mark, by the provider that has the same one. Any other client gets the neutral mark. */
const DRIVERS: Readonly<Record<string, string>> = { claude_code: "claudeAgent", codex: "codex", cursor: "cursor", gemini: "gemini", opencode: "opencode" };

export function JobClientIcon({ client, className }: { readonly client: JobClient; readonly className: string }) {
  return (
    <span data-job-client={client.kind} className="inline-flex shrink-0">
      <ProviderInstanceIcon driverKind={ProviderDriverKind.make(DRIVERS[client.kind] ?? "other")} displayName={client.label} iconClassName={className} />
    </span>
  );
}
