// Provider execution mode capability matrix for V1ThreadComposer (U-23b).
// Filters the runtime mode dropdown to modes actually supported by the active provider driver
// (or explicit provider/prop capability lists), while remaining forward-compatible with
// host-advertised `supportedRuntimeModes` fields.
import type { RuntimeMode } from "@goat2/contracts";
import type { ServerProviderEntry } from "@goat2/contracts-rs";

const ALL_MODES: ReadonlyArray<RuntimeMode> = [
  "approval-required",
  "auto-accept-edits",
  "auto",
  "full-access",
];

const KNOWN_MODES: ReadonlySet<string> = new Set<string>(ALL_MODES);

function isKnownRuntimeMode(value: string): value is RuntimeMode {
  return KNOWN_MODES.has(value);
}

/** Static driver -> supported runtime modes capability matrix matching GOAT 2 engine drivers. */
export const PROVIDER_DRIVER_RUNTIME_MODES: Readonly<Record<string, ReadonlyArray<RuntimeMode>>> = {
  codex: ALL_MODES,
  claudeAgent: ALL_MODES,
  antigravity: ALL_MODES,
  opencode: ALL_MODES,
  acpRegistry: ALL_MODES,
  grok: ["approval-required", "auto", "full-access"],
  fx: ["approval-required", "auto", "full-access"],
  pi: ["approval-required", "auto-accept-edits", "full-access"],
  omo: ALL_MODES,
  mhc: ["approval-required", "auto-accept-edits", "full-access"],
  muse: ["approval-required", "full-access"],
  devinCloud: ["full-access"],
  claudeCloud: ["approval-required"],
};

const FX_SUPPORTED_MODES: ReadonlyArray<RuntimeMode> = [
  "approval-required",
  "auto",
  "full-access",
];

function normalizeSupportedRuntimeModes(raw: unknown): ReadonlyArray<RuntimeMode> | undefined {
  if (!Array.isArray(raw)) return undefined;
  const seen = new Set<RuntimeMode>();
  const normalized: RuntimeMode[] = [];
  for (const item of raw) {
    if (typeof item === "string" && isKnownRuntimeMode(item) && !seen.has(item)) {
      seen.add(item);
      normalized.push(item);
    }
  }
  return normalized.length > 0 ? normalized : undefined;
}

function readObjectProperty(value: unknown, key: string): unknown {
  if (typeof value !== "object" || value === null) return undefined;
  if (!(key in value)) return undefined;
  return (value as Record<string, unknown>)[key];
}

export interface ResolveProviderSupportedRuntimeModesInput {
  readonly supportedRuntimeModes?: ReadonlyArray<RuntimeMode> | null | undefined;
  readonly providerDriver?: string | null | undefined;
  readonly providerEntry?: ServerProviderEntry | null | undefined;
}

/**
 * Resolves the supported runtime modes for the active composer provider in priority order:
 * 1. Explicit non-empty `supportedRuntimeModes` prop (filtered to valid `RuntimeMode` strings)
 * 2. Host-advertised `providerEntry.capabilityManifest.supportedRuntimeModes`
 * 3. Legacy/forward-compatible `supportedRuntimeModes` array on `providerEntry` or `providerEntry.probe`
 * 4. Driver capability matrix for `providerDriver ?? providerEntry?.driver`
 * 5. `undefined` (all 4 modes via `resolveCompatibleRuntimeMode`)
 */
export function resolveProviderSupportedRuntimeModes(
  input: ResolveProviderSupportedRuntimeModesInput,
): ReadonlyArray<RuntimeMode> | undefined {
  const explicitProp = normalizeSupportedRuntimeModes(input.supportedRuntimeModes);
  if (explicitProp) return explicitProp;

  const manifestModes = normalizeSupportedRuntimeModes(
    input.providerEntry?.capabilityManifest?.supportedRuntimeModes,
  );
  if (manifestModes) return manifestModes;

  const entryModes = normalizeSupportedRuntimeModes(
    readObjectProperty(input.providerEntry, "supportedRuntimeModes"),
  );
  if (entryModes) return entryModes;

  const probeModes = normalizeSupportedRuntimeModes(
    readObjectProperty(input.providerEntry?.probe, "supportedRuntimeModes"),
  );
  if (probeModes) return probeModes;

  const driver = input.providerDriver ?? input.providerEntry?.driver ?? null;
  if (!driver) return undefined;

  if (driver === "fx") {
    // GOAT 2 handles full-access permission approval for fx itself (probe_fx.rs / registry/modes.rs).
    return FX_SUPPORTED_MODES;
  }

  if (Object.prototype.hasOwnProperty.call(PROVIDER_DRIVER_RUNTIME_MODES, driver)) {
    return PROVIDER_DRIVER_RUNTIME_MODES[driver];
  }

  return undefined;
}

/**
 * Ensures the thread's real active `runtimeMode` is always present in the selectable options
 * so the footer never displays a misleading stricter label than what the thread actually runs in.
 */
export function includeActiveRuntimeMode(
  activeMode: RuntimeMode,
  supported: ReadonlyArray<RuntimeMode> | undefined,
): ReadonlyArray<RuntimeMode> | undefined {
  if (!supported || supported.length === 0) return undefined;
  if (!isKnownRuntimeMode(activeMode) || supported.includes(activeMode)) {
    return supported;
  }
  return ALL_MODES.filter((mode) => mode === activeMode || supported.includes(mode));
}
