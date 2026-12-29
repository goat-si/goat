// Strip inherited GIT_* vars from hooks/rebase/bisect so child git commands operate on their cwd, not the parent checkout.
const isGitEnvName = (name: string) => name.toUpperCase().startsWith("GIT_");

const TEST_GIT_CONFIG_NAME = /^GIT_CONFIG_(?:COUNT|KEY_\d+|VALUE_\d+)$/i;

export const removeInheritedGitEnv = (env: NodeJS.ProcessEnv): void => {
  for (const name of Object.keys(env)) {
    if (isGitEnvName(name)) delete env[name];
  }
};

export const isolatedGitEnv = (env: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv => {
  const isolated = { ...env };
  for (const name of Object.keys(isolated)) {
    const safeIsolation =
      (name === "GIT_CONFIG_GLOBAL" && isolated[name] === "/dev/null") ||
      (name === "GIT_CONFIG_NOSYSTEM" && isolated[name] === "1");
    if (isGitEnvName(name) && !TEST_GIT_CONFIG_NAME.test(name) && !safeIsolation)
      delete isolated[name];
  }
  return isolated;
};
