// patch_provider_accounts as the host answers it (crates/goat2-host-core provider_accounts.rs), on the demo host's settings
// and provider list.
import type { HostSettings, ProviderAccountEdit, ProviderAccounts } from "@goat2/contracts-rs";
import type { FakeProviders } from "../fakeProviders.ts";

export type FakeAccountEdit =
  | { readonly ok: true; readonly settings: HostSettings; readonly value: ProviderAccounts }
  | { readonly ok: false; readonly reason: string; readonly message: string };

export function fakePatchProviderAccounts(settings: HostSettings, providers: FakeProviders, driver: string, edit: ProviderAccountEdit, working: readonly string[] = []): FakeAccountEdit {
  const defaults = { ...settings.driverDefaultAccounts };
  const order = { ...settings.providerAccountOrder };
  const paused = { ...settings.pausedAccounts };
  for (const id of edit.kind === "set_order" ? edit.instanceIds : [edit.instanceId]) {
    const entry = providers.entries.find((e) => e.instanceId === id);
    if (!entry) return { ok: false, reason: "provider_not_found", message: "No provider instance named '" + id + "'." };
    if (entry.driver !== driver) return { ok: false, reason: "invalid_request", message: id + " is an account of " + entry.driver + ", not of " + driver };
    if (edit.kind !== "set_default") continue;
    if (!entry.enabled) return { ok: false, reason: "account_disabled", message: id + " is turned off. Turn it on before making it the default." };
    if (paused[driver]?.includes(id)) return { ok: false, reason: "account_paused", message: id + " is paused. Resume it before making it the default." };
  }
  // The threads with work on the driver's other accounts, which a host with threads counts.
  const elsewhere = "instanceId" in edit ? working.filter((w) => w !== edit.instanceId && providers.entries.some((e) => e.instanceId === w && e.driver === driver)).length : 0;
  const asked = edit.kind === "move_threads" || (edit.kind === "set_default" && (settings.driverDefaultAccounts?.[driver] ?? driver) !== edit.instanceId && settings.runningSessionSwitchPolicy !== "keep");
  if (edit.kind === "move_threads") {
    // Only counted: the demo host has no engine to move a thread to.
  } else if (edit.kind === "set_default") {
    if (edit.instanceId === driver) delete defaults[driver];
    else defaults[driver] = edit.instanceId;
  } else if (edit.kind === "set_order") order[driver] = [...edit.instanceIds];
  else if (edit.kind === "set_paused") {
    paused[driver] = [...(paused[driver] ?? []).filter((id) => id !== edit.instanceId), ...(edit.paused ? [edit.instanceId] : [])];
    providers.setHealth(edit.instanceId, edit.paused ? { status: "closed", closedReason: "paused", diagnosticReason: "You paused this account." } : undefined);
  } else providers.rename(edit.instanceId, edit.displayName.trim());
  return {
    ok: true,
    settings: { ...settings, driverDefaultAccounts: defaults, providerAccountOrder: order, pausedAccounts: paused },
    value: {
      driver, defaultInstanceId: defaults[driver] ?? driver, order: order[driver] ?? [], paused: paused[driver] ?? [],
      ...(asked && (elsewhere > 0 || edit.kind === "move_threads") ? { affectedThreads: elsewhere } : {}),
      ...(edit.kind === "set_display_name" && edit.displayName.trim() ? { displayName: edit.displayName.trim() } : {}),
    },
  };
}

const POLICY = ["automaticAccountSwitching", "excludeApiKeysFromAutoSwitch", "codexAllowExtraCredits", "claudeOAuthUsageChecks", "runningSessionSwitchPolicy"] as const;
/** The account rules an update_settings frame carries. */
export const fakeAccountPolicy = (frame: Partial<Pick<HostSettings, (typeof POLICY)[number]>>): Partial<HostSettings> =>
  Object.fromEntries(POLICY.filter((key) => frame[key] !== undefined).map((key) => [key, frame[key]]));
