export function makeProviderClientRegistry<T extends { readonly driverKind: string }>(
  definitions: ReadonlyArray<T>,
) {
  const byDriver = new Map<string, T>();
  for (const definition of definitions) {
    if (byDriver.has(definition.driverKind)) {
      throw new Error(`Provider driver '${definition.driverKind}' is defined more than once.`);
    }
    byDriver.set(definition.driverKind, definition);
  }
  return {
    definitions,
    get: (driverKind: string | undefined): T | undefined =>
      driverKind === undefined ? undefined : byDriver.get(driverKind),
  };
}
