// Where the App Connections dialog lives in the window. Its code loads on first use and stays mounted after that, so it
// closes with its own transition.
import { Suspense, useState } from "react";
import { LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { AppConnectionsDialog } from "../app/workspacePrewarm.ts";
import type { AppConnectionsDialogProps } from "./AppConnectionsDialog.tsx";
import { useAppConnectionsState } from "./appConnectionsStore.ts";

export function AppConnectionsHost(props: AppConnectionsDialogProps) {
  const { open } = useAppConnectionsState();
  const [used, setUsed] = useState(false);
  if (open && !used) setUsed(true);
  if (!open && !used) return null;
  return (
    <LazyRouteBoundary route="app-connections">
      <Suspense fallback={null}><AppConnectionsDialog {...props} /><LazyRouteLoaded route="app-connections" /></Suspense>
    </LazyRouteBoundary>
  );
}
