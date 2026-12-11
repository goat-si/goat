// Moved to @goat2/client (Cut 3C); v1 callers keep this path. hubLinkOfMachine stays here: only v1's
// tests call it.
export * from "@goat2/client/hub-link-traffic";

/** The Remote Link Child a Fleet machine is: its dispatcher alias, any alias that named it, or its label. */
export function hubLinkOfMachine<
  Device extends { readonly alias: string; readonly tunnel: unknown },
>(
  devices: ReadonlyArray<Device>,
  machine: {
    readonly label: string;
    readonly sshHost: { readonly alias: string } | null;
    readonly reportedAliases: ReadonlyArray<{ readonly alias: string }>;
  },
): Device | null {
  const names = new Set([
    ...(machine.sshHost === null ? [] : [machine.sshHost.alias]),
    ...machine.reportedAliases.map(({ alias }) => alias),
    machine.label,
  ]);
  return devices.find((device) => device.tunnel !== null && names.has(device.alias)) ?? null;
}
