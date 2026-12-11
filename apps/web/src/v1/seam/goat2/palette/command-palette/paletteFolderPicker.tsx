// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { clonePickedFolder } from "../../../../components/CommandPaletteClonePickedFolder";
import { type DesktopWslState } from "@goat2/contracts";
import {
  desktopLocalBackendId,
  readDesktopPrimaryBootstrap,
} from "../../../../connection/desktopLocal";
import { readLocalApi } from "../../../../localApi";
import { isWindowsPlatform } from "../../../../lib/utils";
import {
  applyWslEnvironmentConfiguration,
  parseWslUncPath,
  resolveProjectPickerTarget,
  resolveWslProjectSelection,
} from "../../../../wslPaths";
import { stackedThreadToast, toastManager } from "../../../../components/ui/toast";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteProjectSubmitBag } from "./paletteProjectSubmit";
import type { PaletteInputStateBag } from "./usePaletteInputState";

/** Opens a project folder from the native file manager (WSL aware). */
type PaletteFolderPickerInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag & PaletteProjectSubmitBag & PaletteInputStateBag,
  | "addProjectCloneFlow"
  | "browseDesktopInstanceId"
  | "browseEnvironmentId"
  | "browseEnvironmentPlatform"
  | "canOpenProjectFromFileManager"
  | "desktopLocalBootstraps"
  | "environments"
  | "fileManagerInitialPath"
  | "handleAddProject"
  | "handleAddProjectForEnvironment"
  | "isPickingProjectFolder"
  | "pinnedCloneDirectoryName"
  | "primaryEnvironmentId"
  | "setIsPickingProjectFolder"
  | "submitAddProjectCloneFlow"
>;

export function createPaletteFolderPicker(ctx: PaletteFolderPickerInput) {
  const {
    addProjectCloneFlow,
    browseDesktopInstanceId,
    browseEnvironmentId,
    browseEnvironmentPlatform,
    canOpenProjectFromFileManager,
    desktopLocalBootstraps,
    environments,
    fileManagerInitialPath,
    handleAddProject,
    handleAddProjectForEnvironment,
    isPickingProjectFolder,
    pinnedCloneDirectoryName,
    primaryEnvironmentId,
    setIsPickingProjectFolder,
    submitAddProjectCloneFlow,
  } = ctx;
  const handleOpenProjectFromFileManager = async () => {
    if (!canOpenProjectFromFileManager || isPickingProjectFolder) {
      return;
    }
    const api = readLocalApi();
    if (!api) {
      return;
    }

    setIsPickingProjectFolder(true);
    let pickedPath: string | null = null;
    let desktopWslState: DesktopWslState | null = null;
    try {
      desktopWslState =
        browseEnvironmentId === primaryEnvironmentId && browseEnvironmentPlatform === "Linux"
          ? ((await (
              window.goat2Desktop?.getWslState ?? window.desktopBridge?.getWslState
            )?.().catch(() => null)) ?? null)
          : null;
      // WSL-only primaries need their pool id from desktop settings; the native picker converts WSL UNC
      // paths.
      const pickerTargetEnvironmentId = resolveProjectPickerTarget({
        browseEnvironmentId,
        primaryEnvironmentId,
        desktopInstanceId: browseDesktopInstanceId,
        wslConfiguration: desktopWslState,
      });
      const pickerOptions = {
        ...(fileManagerInitialPath ? { initialPath: fileManagerInitialPath } : {}),
        ...(pickerTargetEnvironmentId ? { targetEnvironmentId: pickerTargetEnvironmentId } : {}),
      };
      pickedPath = await api.dialogs.pickFolder(
        Object.keys(pickerOptions).length > 0 ? pickerOptions : undefined,
      );
    } catch {
      setIsPickingProjectFolder(false);
      return;
    }
    setIsPickingProjectFolder(false);
    if (!pickedPath) {
      return;
    }
    if (parseWslUncPath(pickedPath)) {
      if (desktopWslState === null) {
        desktopWslState =
          (await (window.goat2Desktop?.getWslState ?? window.desktopBridge?.getWslState)?.().catch(
            () => null,
          )) ?? null;
      }
      let primaryRunningDistro: string | null = null;
      try {
        primaryRunningDistro = readDesktopPrimaryBootstrap()?.runningDistro ?? null;
      } catch {}
      const selection = resolveWslProjectSelection(
        pickedPath,
        applyWslEnvironmentConfiguration(
          environments.flatMap((environment) => {
            const backendId = desktopLocalBackendId(environment.entry.target);
            if (!backendId) {
              return [];
            }

            const bootstrap = desktopLocalBootstraps.find(
              (candidate) => candidate.httpBaseUrl === environment.displayUrl,
            );
            const runningDistro = bootstrap?.runningDistro ?? null;
            return [{ environmentId: environment.environmentId, backendId, runningDistro }];
          }),
          primaryEnvironmentId,
          desktopWslState ?? null,
          primaryRunningDistro,
        ),
      );
      if (!selection) {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: "Could not add WSL project",
            description: "Start the matching WSL backend, then choose the folder again.",
          }),
        );
        return;
      }
      if (
        await clonePickedFolder({
          flow: addProjectCloneFlow,
          path: selection.linuxPath,
          environmentId: selection.environmentId,
          name: pinnedCloneDirectoryName,
          caseSensitive: true,
          submit: submitAddProjectCloneFlow,
        })
      )
        return;
      await handleAddProjectForEnvironment({
        environmentId: selection.environmentId,
        rawCwd: selection.linuxPath,
        platform: "Linux",
        currentProjectCwd: null,
      });
      return;
    }
    if (
      await clonePickedFolder({
        flow: addProjectCloneFlow,
        path: pickedPath,
        name: pinnedCloneDirectoryName,
        caseSensitive: !isWindowsPlatform(browseEnvironmentPlatform),
        submit: submitAddProjectCloneFlow,
      })
    )
      return;
    await handleAddProject(pickedPath);
  };
  return { handleOpenProjectFromFileManager };
}

export type PaletteFolderPickerBag = ReturnType<typeof createPaletteFolderPicker>;
