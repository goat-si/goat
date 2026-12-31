import { getBrowserApi } from "./browserRuntime.ts";

const FAILURES: ReadonlyArray<readonly [RegExp, string]> = [
  [/native messaging host not found/iu, "not_installed"],
  [/native messaging host is forbidden/iu, "host_forbidden"],
  [/failed to start native messaging host/iu, "host_start_failed"],
];

/**
 * Why the native host is not there, read inside the port's onDisconnect: Chrome says it only then, in fixed English.
 * Null for every other end of a port, such as a host that quit.
 */
export function readNativeHostFailure(): { readonly code: string; readonly message: string } | null {
  const message = getBrowserApi()?.runtime.lastError?.message ?? "";
  const code = FAILURES.find(([pattern]) => pattern.test(message))?.[1];
  return code === undefined ? null : { code, message };
}
