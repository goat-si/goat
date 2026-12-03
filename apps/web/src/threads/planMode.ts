export function interactionModeAvailable(input: { enabled: boolean; supported: boolean; remote: boolean; bot: boolean }): boolean {
  return input.enabled && input.supported && !input.remote && !input.bot;
}
