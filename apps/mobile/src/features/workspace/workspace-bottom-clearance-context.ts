import { createContext, use } from "react";

/**
 * Pure React context for Android phone floating-dock bottom clearance so tab screens never
 * pull Expo/navigation modules into pure unit tests.
 */
export const WorkspaceFloatingDockClearanceContext = createContext<number | undefined>(undefined);

export function useWorkspaceFloatingDockClearance(): number | undefined {
  return use(WorkspaceFloatingDockClearanceContext);
}
