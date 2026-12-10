// What the helper's own children inherit. ELECTRON_RUN_AS_NODE is needed only to start the helper on the
// app's binary, and it breaks every Electron app an engine or agent launches. On the Node the app ships
// beside the helper, the host keeps NODE_OPTIONS away from the helper's own Node (the app's binary never
// read it either) and carries it in CHILD_NODE_OPTIONS for the engines and agents the helper starts
// (goat2-engine-sdk HelperLaunch::command).
export const CHILD_NODE_OPTIONS = "GOAT2_HELPER_CHILD_NODE_OPTIONS";

export function prepareChildEnv(env: NodeJS.ProcessEnv): void {
  delete env["ELECTRON_RUN_AS_NODE"];
  const carried = env[CHILD_NODE_OPTIONS];
  if (carried === undefined) return;
  delete env[CHILD_NODE_OPTIONS];
  if (env["NODE_OPTIONS"] === undefined) env["NODE_OPTIONS"] = carried;
}
