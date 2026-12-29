import type { PasskeyBridgeConnection } from "./types.ts";

export const PASSKEY_BRIDGE_SOCKET_ENV = "GOAT2_PASSKEY_BRIDGE_SOCKET";
export const PASSKEY_BRIDGE_TOKEN_ENV = "GOAT2_PASSKEY_BRIDGE_TOKEN";
export const PASSKEY_HELPER_ENV = "GOAT2_PASSKEY_HELPER";

export const PASSKEY_BRIDGE_ENV_NAMES = [
  PASSKEY_BRIDGE_SOCKET_ENV,
  PASSKEY_BRIDGE_TOKEN_ENV,
  PASSKEY_HELPER_ENV,
] as const;

// External child processes must never inherit bridge credentials or helper overrides.
export function stripPasskeyBridgeEnv(env: NodeJS.ProcessEnv): void {
  for (const name of PASSKEY_BRIDGE_ENV_NAMES) {
    delete env[name];
  }
}

export function applyPasskeyBridgeEnv(
  env: NodeJS.ProcessEnv,
  connection: PasskeyBridgeConnection | null,
): void {
  stripPasskeyBridgeEnv(env);
  if (connection === null) return;
  env[PASSKEY_BRIDGE_SOCKET_ENV] = connection.socketPath;
  env[PASSKEY_BRIDGE_TOKEN_ENV] = connection.authToken;
}
