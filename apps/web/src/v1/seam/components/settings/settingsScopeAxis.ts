// GOAT 2 exposes one local machine, so there are no duplicate machine labels to disambiguate.
export function settingsScopeEnvironmentLabel(environment: { readonly label: string }, _environments: readonly unknown[]): string {
  return environment.label;
}
