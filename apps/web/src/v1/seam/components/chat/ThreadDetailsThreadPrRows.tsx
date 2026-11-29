// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/chat/ThreadDetailsThreadPrRows.tsx @916b5ccc1b2. GOAT 2
// cards carry no pull requests yet: no thread has one and there are no rows.
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";

export function threadShellHasPullRequest(_thread: EnvironmentThreadShell | null): boolean {
  return false;
}
export function ThreadDetailsThreadPrRows(_props: Record<string, unknown>): null {
  return null;
}
