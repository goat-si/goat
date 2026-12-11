import type { EnvironmentId } from "@goat2/contracts";
import * as Dialog from "../../components/ui/Dialog";
import { environmentCatalog } from "../../connection/catalog";
import { appAtomRegistry } from "../../state/atom-registry";
import { hubDependentsNotice } from "../../state/hub-dependents";

/**
 * Change hub removes the old hub once the new one connects. When machines are reached only through the old hub, that
 * removal takes them and their drafts and unsent messages too, so ask first; declining keeps the old hub saved
 * (GOAT 1 #3633, P0-02.2).
 */
export function confirmHubRemoval(hubEnvironmentId: EnvironmentId, hubLabel: string): Promise<boolean> {
  const notice = hubDependentsNotice(
    appAtomRegistry.get(environmentCatalog.catalogValueAtom).entries,
    hubEnvironmentId,
    hubLabel,
  );
  if (notice === null) return Promise.resolve(true);
  return new Promise((resolve) => {
    Dialog.confirm({
      title: `Remove ${hubLabel}?`,
      message: `The new hub is connected. ${notice}`,
      cancelText: `Keep ${hubLabel}`,
      confirmText: "Remove",
      destructive: true,
      onConfirm: () => resolve(true),
      onCancel: () => resolve(false),
    });
  });
}
