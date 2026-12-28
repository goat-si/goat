// The port the lifted v1 provider screens read through (surfaces.ts installProviderPort): its method names, streams,
// entries and shape. Declared on the GOAT 2 side so providers/context.tsx and hostProviderPort.ts, which seam files
// import, type against it without reaching into the lifted screens (PART_HOT W4 §6 W3); surfaces.types.ts re-exports it.

/** v1 method names the lifted provider screens call; GOAT 2's adapter (apps/web/src/providers/hostProviderPort.ts)
 * answers each with a provider frame (docs/part2/provider-wire.md) or refuses it. */
export type ProviderPortMethod =
  | "server.refreshProviders"
  | "server.updateProvider"
  | "server.searchAcpRegistry"
  | "server.prepareAcpRegistryAgent"
  | "server.uninstallAcpRegistryManagedBinary"
  | "server.acceptAcpRegistryUrlAuth"
  | "server.listAcpRegistrySessions"
  | "goat2.setProviderInstance"
  | "provider.consumeResetCredit"
  | "providerInstall.start"
  | "providerInstall.cancel"
  | "providerInstall.remove"
  | "providerAuth.start"
  | "providerAuth.respond"
  | "providerAuth.complete"
  | "providerAuth.cancel"
  | "providerAuth.logout";
export type ProviderPortStream = "providerAuth.subscribe" | "providerInstall.subscribe";

/** One providers-frame entry as the port hands it to the v1 screens (wire ServerProviderEntry). */
export interface ProviderPortEntry {
  readonly instanceId: string;
  readonly driver: string;
  readonly displayName?: string;
  readonly accountName?: string;
  readonly enabled: boolean;
  readonly acpAgentId?: string;
  readonly setup?: { readonly canAuthenticate: boolean; readonly canInstall: boolean; readonly documentationUrl?: string };
  readonly probe: unknown;
  readonly authFlow?: unknown;
  readonly install?: unknown;
}

export interface ProviderPortShape {
  /** Full provider list now (if known) and on every change. */
  readonly subscribe: (listener: (entries: ReadonlyArray<ProviderPortEntry>) => void) => () => void;
  /** Answers a v1 method; rejects with an Error whose message is shown to the person. */
  readonly call: (method: ProviderPortMethod, payload: unknown) => Promise<unknown>;
  /** A v1 subscription's values (sign-in flow, install progress). */
  readonly watch: (method: ProviderPortStream, payload: unknown, listener: (value: unknown) => void) => () => void;
}
