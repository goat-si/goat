import {
  supportsMemoryProtocol,
  type EnvironmentId,
  type ExecutionEnvironmentCapabilities,
} from "@goat2/contracts";
import type { Goat2PhoneCapability } from "../../state/goat2PhoneCapabilities";

/** Phone capability a GOAT 2 host advertises in phone_hello when it serves its own memory methods. */
const GOAT2_HOST_MEMORY_CAPABILITY: Goat2PhoneCapability = "host_memory";

/**
 * GOAT 2 hosts serve memory through their own methods and never set capabilities.memory, so
 * they are recognized by the route they are reached on and the phone capability they advertise.
 */
export function isGoat2HostMemoryAvailable(input: {
  readonly isGoat2Pen: boolean;
  readonly phoneCapabilities: ReadonlyArray<string>;
}): boolean {
  return input.isGoat2Pen && input.phoneCapabilities.includes(GOAT2_HOST_MEMORY_CAPABILITY);
}

/** Whether the Memory screen can be opened for an environment, on a v1 or a GOAT 2 host. */
export function isMemoryReachable(input: {
  readonly capabilities: ExecutionEnvironmentCapabilities | null | undefined;
  readonly isGoat2Pen: boolean;
  readonly phoneCapabilities: ReadonlyArray<string>;
}): boolean {
  return (
    (input.capabilities != null && supportsMemoryProtocol(input.capabilities)) ||
    isGoat2HostMemoryAvailable(input)
  );
}

interface MemoryConfigLike {
  readonly environment: { readonly capabilities: ExecutionEnvironmentCapabilities };
}

/**
 * The palette offers Memory for the active thread's environment, or for any environment when no
 * thread is open. `goat2HostMemoryIds` holds the GOAT 2 environments that advertise host memory.
 */
export function memoryPaletteAvailable(input: {
  readonly activeEnvironmentId: EnvironmentId | null;
  readonly configs: ReadonlyMap<EnvironmentId, MemoryConfigLike>;
  readonly goat2HostMemoryIds: ReadonlySet<EnvironmentId>;
}): boolean {
  const v1Supported = (config: MemoryConfigLike | undefined) =>
    config !== undefined && supportsMemoryProtocol(config.environment.capabilities);
  if (input.activeEnvironmentId !== null) {
    return (
      v1Supported(input.configs.get(input.activeEnvironmentId)) ||
      input.goat2HostMemoryIds.has(input.activeEnvironmentId)
    );
  }
  return input.goat2HostMemoryIds.size > 0 || [...input.configs.values()].some(v1Supported);
}
