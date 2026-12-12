// GOAT 2 web UI. Layout and every visual value come from the Paper boards through generated parts
// (src/paper/parts.tsx, scripts/paper-parts.py); this file only wires data and interaction.
// The modules behind it live in src/app/ (AppRoot, Workspace, BotChat and their parts); this entry keeps the public exports.
// BotChat is a route chunk (app/workspaceRoutes.tsx): import it from app/BotChat.tsx, never through this entry.
export { App, applyHostedOriginSceneGate } from "./app/AppRoot.tsx";
