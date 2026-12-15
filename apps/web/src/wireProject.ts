import { ProjectScriptIcon, ThreadEnvMode } from "@goat2/contracts";
import { projectDisplayTitle, type Project } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";

const isIcon = Schema.is(ProjectScriptIcon);
const isEnvMode = Schema.is(ThreadEnvMode);

/** Translate the host's open enums and nullable options into v1's closed project schema. */
export function normalizeWireProject(project: Project): Project {
  const selection = project.defaultModelSelection;
  const { defaultThreadEnvMode, ...rest } = project;
  return {
    ...rest,
    title: projectDisplayTitle(project),
    ...(defaultThreadEnvMode !== undefined && (typeof defaultThreadEnvMode !== "string" || isEnvMode(defaultThreadEnvMode)) ? { defaultThreadEnvMode } : {}),
    defaultModelSelection: selection?.options === null
      ? (({ options: _options, ...model }) => model)(selection)
      : selection,
    scripts: Array.isArray(project.scripts) ? project.scripts.map((script) =>
      script && typeof script.icon === "string" && !isIcon(script.icon) ? { ...script, icon: "play" } : script,
    ) : project.scripts,
  };
}
