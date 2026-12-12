import { Platform } from "react-native";

interface ClipboardHost {
  readonly expo?: {
    readonly modules?: {
      readonly GoatNativeControls?: { readonly clearClipboardIfText?: (text: string) => Promise<boolean> };
    };
  };
}

/**
 * After a pairing link pasted with Paste pairing link paired (#5667): the invite works once, so the link comes off the
 * clipboard while it still holds exactly the pasted text (native ConsumedClipboard.kt). Android only: reading the
 * clipboard on iOS would ask the person to allow a paste again. Resolves whether the clipboard was cleared.
 */
export async function clearConsumedPairingLink(pasted: string): Promise<boolean> {
  if (Platform.OS !== "android" || pasted.length === 0) return false;
  const clear = (globalThis as ClipboardHost).expo?.modules?.GoatNativeControls?.clearClipboardIfText;
  if (typeof clear !== "function") return false;
  try {
    return await clear(pasted);
  } catch {
    console.warn("Could not clear the used pairing link from the clipboard.");
    return false;
  }
}
