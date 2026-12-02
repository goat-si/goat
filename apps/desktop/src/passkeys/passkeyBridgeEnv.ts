import type { PasskeyBridgeConnection } from "./types.ts";

export const PASSKEY_BRIDGE_SOCKET_ENV = "GOAT2_PASSKEY_BRIDGE_SOCKET";
export const PASSKEY_BRIDGE_TOKEN_ENV = "GOAT2_PASSKEY_BRIDGE_TOKEN";
export const PASSKEY_HELPER_ENV = "GOAT2_PASSKEY_HELPER";

export const PASSKEY_BRIDGE_ENV_NAMES = [
  PASSKEY_BRIDGE_SOCKET_ENV,
  PASSKEY_BRIDGE_TOKEN_ENV,
  PASSKEY_HELPER_ENV,
] as const;

/**
 * Strips any inherited passkey bridge socket, session token, or helper override variables from an
 * environment object so external child processes never inherit private passkey bridge credentials.
 */
export function stripPasskeyBridgeEnv(env: NodeJS.ProcessEnv): void {
  for (const name of PASSKEY_BRIDGE_ENV_NAMES) {
    delete env[name];
  }
}

/**
 * Configures the supervised host process environment with the active macOS passkey bridge socket
 * and per-session bearer token, or clears stale inherited values when no bridge is running.
 */
export function applyPasskeyBridgeEnv(
  env: NodeJS.ProcessEnv,
  connection: PasskeyBridgeConnection | null,
): void {
  stripPasskeyBridgeEnv(env);
  if (connection === null) return;
  env[PASSKEY_BRIDGE_SOCKET_ENV] = connection.socketPath;
  env[PASSKEY_BRIDGE_TOKEN_ENV] = connection.authToken;
}
