import type { ReactNode } from "react";
import { V1WorktreeSettingsSection } from "../../surfaces.ts";

/** Requires a live HostProvider feed. The section supplies its own v1 styling boundary. */
export function WorktreeSettingsSection({ leadingRow }: { readonly leadingRow?: ReactNode } = {}) {
  return <V1WorktreeSettingsSection leadingRow={leadingRow} />;
}
