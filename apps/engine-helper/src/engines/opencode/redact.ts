import type { EngineHost } from "../../engine.ts";
import type { InitializeParams } from "../../protocol.ts";
import { createSafeHost } from "../../redact.ts";

// Redact known credentials before any engine-produced text reaches the host.
export function safeHost(
  host: EngineHost,
  params: InitializeParams,
  extraSecrets: ReadonlyArray<string> = [],
): EngineHost {
  return createSafeHost(host, { params, extraSecrets });
}
