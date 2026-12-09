import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";
import { isWorkspaceCatalogPending, type WorkspaceState } from "../../state/workspaceModel";

export const NO_THREADS_DETAIL =
  "Start a thread and an agent gets to work on one of your machines.";

export type HomeEmptyStateActionKind = "pair" | "retry" | "new-thread" | "manage-machines" | null;

export interface HomeEmptyState {
  readonly title: string;
  readonly detail: string;
  readonly loading: boolean;
  readonly showSkeleton: boolean;
  readonly showsAddEnvironment: boolean;
  readonly actionKind: HomeEmptyStateActionKind;
}

export function deriveHomeEmptyState(
  catalogState: WorkspaceState,
  projectCount: number,
  gt: SafeGTFn = fallbackTranslate,
): HomeEmptyState {
  const emptyState = deriveEmptyState(catalogState, projectCount, gt);
  return {
    ...emptyState,
    showSkeleton: emptyState.loading,
    showsAddEnvironment: !emptyState.loading && !catalogState.hasReadyEnvironment,
  };
}

function deriveEmptyState(
  catalogState: WorkspaceState,
  projectCount: number,
  gt: SafeGTFn,
): Omit<HomeEmptyState, "showsAddEnvironment" | "showSkeleton"> {
  if (catalogState.isLoadingConnections) {
    return {
      title: gt("Loading environments"),
      detail: gt("Checking saved environments on this device."),
      loading: true,
      actionKind: null,
    };
  }

  if (!catalogState.hasConnections) {
    return {
      title: gt("Connect your hub"),
      detail: gt("Scan the QR code your hub shows to see its sessions here."),
      loading: false,
      actionKind: "pair",
    };
  }

  if (
    (catalogState.connectionState === "available" ||
      catalogState.connectionState === "offline" ||
      catalogState.connectionState === "error" ||
      catalogState.connectionState === "unsupported") &&
    !catalogState.hasLoadedShellSnapshot
  ) {
    if (catalogState.connectionState === "unsupported") {
      return {
        title: gt("Client not supported"),
        detail:
          catalogState.connectionError ??
          gt("Update GOAT Mobile or GOAT Desktop so both use a compatible version."),
        loading: false,
        actionKind: "manage-machines",
      };
    }
    if (catalogState.networkStatus === "offline" || catalogState.connectionState === "offline") {
      return {
        title: gt("Environment unavailable"),
        detail:
          catalogState.connectionError ??
          gt("This phone is offline or cannot reach your machine. Check your network, then retry."),
        loading: false,
        actionKind: "retry",
      };
    }
    return {
      title: gt("Environment unavailable"),
      detail:
        catalogState.connectionError ??
        gt("The saved environment is offline. Check the URL or start the environment, then retry."),
      loading: false,
      actionKind: "retry",
    };
  }

  if (isWorkspaceCatalogPending(catalogState)) {
    return {
      title: catalogState.hasReadyEnvironment
        ? gt("Loading threads")
        : gt("Connecting to environment"),
      detail: gt("Loading projects and threads from the saved environment."),
      loading: true,
      actionKind: null,
    };
  }

  if (projectCount === 0 && catalogState.hasLoadedShellSnapshot) {
    return {
      title: gt("No projects found"),
      detail: gt("The connected environment did not report any projects. Add a project on your computer or start a thread."),
      loading: false,
      actionKind: "new-thread",
    };
  }

  return {
    title: gt("No threads yet"),
    detail: gt("Start a thread and an agent gets to work on one of your machines."),
    loading: false,
    actionKind: catalogState.hasReadyEnvironment ? "new-thread" : "retry",
  };
}
