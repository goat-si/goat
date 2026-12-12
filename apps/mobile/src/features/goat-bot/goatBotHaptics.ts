/**
 * Subtle tactile selection feedback for bot chat actions (tagging, suggestion picks, sending,
 * tab switches, scroll jumps). Lazy-loaded so jsdom tests and unsupported devices never throw.
 */
import { loadHaptics } from "../../native/lazyNativeModules";

export function triggerGoatBotSelectionHaptic(): void {
  void loadHaptics()
    .then((Haptics) => Haptics.selectionAsync())
    .catch(() => {});
}
