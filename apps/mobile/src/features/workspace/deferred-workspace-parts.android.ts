// Workspace parts Android does not show on the first frame. Each loader calls require() with a literal path so
// Metro still bundles the module; it runs when the part first renders (an Inbox or Library tab, the terminal
// launcher, the new chat or terminal sheet) instead of at app start (startupModuleGraph.test.ts).
import { deferredScreen } from "../layout/deferredRouteScreen";

const loadWorkspaceExtraTab = () =>
  require("./WorkspaceExtraTab") as typeof import("./WorkspaceExtraTab");
export const DeferredWorkspaceExtraTab = deferredScreen(
  () => loadWorkspaceExtraTab().WorkspaceExtraTab,
);

const loadNewTerminalSheet = () =>
  require("../terminal/NewTerminalSheet") as typeof import("../terminal/NewTerminalSheet");
export const DeferredNewTerminalSheet = deferredScreen(
  () => loadNewTerminalSheet().NewTerminalSheet,
);

const loadNewChatOrTerminalSheet = () =>
  require("./NewChatOrTerminalSheet") as typeof import("./NewChatOrTerminalSheet");
export const DeferredNewChatOrTerminalSheet = deferredScreen(
  () => loadNewChatOrTerminalSheet().NewChatOrTerminalSheet,
);
