// The path helpers live in projectPaths.ts, which the web imports alone (operations/projects.ts and projectGrouping.ts
// import it directly for the same reason); the command and atom modules stay behind this barrel.
export * from "./projectPaths.ts";
export * from "./projectCommands.ts";
export * from "./projectEntities.ts";
export * from "./projectRemoval.ts";
