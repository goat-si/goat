// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/useSidebarBranch.ts @916b5cc. GOAT 2 has no VCS queries yet (Part 3), so a row has no live branch status (v1's "not leased / no data" answer); withoutRemovedCheckout is copied verbatim (useSidebarBranch.ts:36-40).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, VcsStatusResult } from "@goat2/contracts";

export function useSidebarBranch(
  _thread: {
    readonly environmentId: EnvironmentId;
    readonly branch: string | null;
    readonly worktreePath: string | null;
  },
  _cwd: string | null,
  _leased: boolean,
): VcsStatusResult | null {
  return null;
}

export function withoutRemovedCheckout<
  T extends { readonly branch: string | null; readonly worktreePath: string | null },
>(thread: T, gitStatus: { readonly isRepo?: boolean | undefined } | null): T {
  return gitStatus?.isRepo === false ? { ...thread, branch: null, worktreePath: null } : thread;
}
