export function isMiniMaxCode(settings: unknown): boolean {
  if (!settings || typeof settings !== "object") return false;
  const value = settings as Record<string, unknown>;
  return (
    value.source === "local" &&
    typeof value.commandPath === "string" &&
    value.commandPath.trim().split("/").at(-1) === "mcode" &&
    Array.isArray(value.commandArgs) &&
    value.commandArgs.length === 1 &&
    value.commandArgs[0] === "acp"
  );
}
