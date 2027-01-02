import { nativeAddon, type NativeAddonDeps } from "../app/nativeAddon.ts";

/**
 * Lets a Command key finish the open Korean syllable and then do its work, as in the text fields of macOS. Chromium alone only finishes
 * the syllable, and the person has to press the key again (native/open-syllable/OpenSyllable.m).
 */
export function finishSyllableBeforeCommandKeys(d: NativeAddonDeps & { readonly log: (line: string) => void }): void {
  const still = "command keys: an open syllable still takes the first one: ";
  try {
    const addon = nativeAddon(d, "open-syllable") as { readonly watch?: () => unknown } | undefined;
    if (addon && addon.watch?.() !== true) d.log(still + "this Chromium has no view with the name that the add-on knows");
  } catch (error) {
    d.log(still + String(error));
  }
}
