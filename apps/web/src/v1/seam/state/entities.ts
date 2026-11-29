// Seam for v1 apps/web/src/state/entities.ts (goat 916b5ccc1b2), shared by lanes F and P2-M. The provider screens read
// projects (ACP custom-model editor) and thread shells (which threads a provider change would stop). GOAT 2 has no
// v1 projects, and P2-M does not wire thread shells: both lists are empty.
// Lane F: the timeline uses useThreadShell only to title and link a "read thread" row; with no v1 shell for other
// threads it returns null and the row shows its unlinked label (v1's own fallback). Planned: GOAT 2 thread cards.
import { type EnvironmentId, type ProjectId, type ProviderInstanceId, type ScopedThreadRef, ThreadId } from "@goat/contracts";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { useMemo } from "react";
import { useHostSelector } from "../../../host/HostProvider.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";

export function useThreadRefs(): ReadonlyArray<ScopedThreadRef> {
  const cards = useHostSelector((snapshot) => snapshot.state.cards, Object.is);
  return useMemo(() => Object.keys(cards).map((id) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(id))), [cards]);
}

export interface Goat2ProjectShell {
  readonly id: ProjectId;
  readonly environmentId: EnvironmentId;
  readonly title: string;
  readonly workspaceRoot: string;
}

export interface Goat2ThreadShell {
  readonly id: ThreadId;
  readonly environmentId: EnvironmentId;
  readonly providerInstanceId: ProviderInstanceId;
  readonly runtime: { readonly activeRunId: string | null } | null;
}

export function useProjects(): ReadonlyArray<Goat2ProjectShell> {
  return [];
}

export function useThreadShells(): ReadonlyArray<Goat2ThreadShell> {
  return [];
}

export function useThreadShell(_ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  return null;
}

// wp7 (MessagesTimeline): the shells the lifted rows read. GOAT 2 has no v1 thread/project shells, so they are null;
// the assistant text comes from the row itself (v1 reads the same text from its atoms).
export function useQuietThreadShell(_ref: ScopedThreadRef | null): EnvironmentThreadShell | null {
  return null;
}

export function readThreadShell(_ref: ScopedThreadRef): EnvironmentThreadShell | null {
  return null;
}

export function useProject(_ref: unknown): { readonly repositoryIdentity?: { readonly rootPath?: string } | null; readonly workspaceRoot?: string } | null {
  return null;
}

export function useAssistantMessageText(
  _ref: ScopedThreadRef | null,
  row: { readonly item: { readonly type: string; readonly text?: string } } | undefined,
): string | null {
  return row?.item.type === "assistant_message" ? (row.item.text ?? null) : null;
}
