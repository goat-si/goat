import { getCloneDestinationForPickedFolder } from "@goat2/client/runtime/operations/projects";
import type { EnvironmentId } from "@goat2/contracts";
import type { AddProjectCloneFlow } from "./CommandPalette.logic";
import { stackedThreadToast, toastManager } from "./ui/toast";
import "../i18n/groups/palette.ts";
import { webT } from "../i18n/index.ts";

export async function clonePickedFolder(input: {
  flow: AddProjectCloneFlow | null;
  path: string;
  environmentId?: EnvironmentId;
  name: string;
  caseSensitive: boolean;
  submit: (path?: string) => Promise<void>;
}) {
  if (input.flow?.step !== "confirm") return false;
  if (input.environmentId !== undefined && input.environmentId !== input.flow.environmentId) {
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title: webT("palette.cloneFailed"),
        description: webT("palette.cloneChooseFolder"),
      }),
    );
    return true;
  }
  await input.submit(
    getCloneDestinationForPickedFolder({
      pickedPath: input.path,
      cloneDirectoryName: input.name,
      caseSensitive: input.caseSensitive,
    }),
  );
  return true;
}
