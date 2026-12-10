// Moved to @goat2/client (Cut 2C): apps/mobile imports it from there; v1 callers keep this path.
export * from "@goat2/client/host-classification";

// No production caller outside v1 uses this, so it stays with v1 instead of shipping in @goat2/client without a caller.
export const formatHostForUrl = (host: string): string =>
  host.includes(":") && !host.startsWith("[") ? `[${host}]` : host;
