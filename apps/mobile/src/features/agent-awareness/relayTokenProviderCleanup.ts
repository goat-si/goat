// Only remoteRegistration owns a provider. Before it loads there's nothing to release.
let releaseProvider: (() => void) | undefined;

export function bindRelayTokenProviderCleanup(release: () => void): void {
  releaseProvider = release;
}

export function releaseRelayTokenProviderIfLoaded(): void {
  // Never defer cleanup across a new sign-in.
  releaseProvider?.();
}
