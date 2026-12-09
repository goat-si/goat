/**
 * Subtle tactile selection feedback for bot chat actions (tagging, suggestion picks, sending,
 * tab switches, scroll jumps). Lazy-loaded so jsdom tests and unsupported devices never throw.
 */
export function triggerGoatBotSelectionHaptic(): void {
  void import("expo-haptics")
    .then((Haptics) => Haptics.selectionAsync())
    .catch(() => {});
}
