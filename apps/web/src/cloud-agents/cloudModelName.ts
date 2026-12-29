// What a session runs, in the words of the composer's own model control: the model, then an effort a person chose.
import type { CloudAgentCapabilities, CloudAgentSessionState } from "@goat2/contracts-rs";
import type { useWebT } from "../i18n/index.ts";
import { translateTrait } from "../providers/ModelCatalogBadges.tsx";

/** null: the start named no model, so the provider chose it. */
export function cloudModelName(session: Pick<CloudAgentSessionState, "model" | "effort">, can: CloudAgentCapabilities | null, t: ReturnType<typeof useWebT>): string | null {
  if (!session.model) return null;
  const name = can?.models.find((entry) => entry.id === session.model)?.label ?? session.model;
  return session.effort ? name + " " + translateTrait(session.effort, t) : name;
}
