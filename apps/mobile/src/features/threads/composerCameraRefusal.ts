import { Linking } from "react-native";

import * as Dialog from "../../components/ui/Dialog";
import type { SafeGTFn } from "../../i18n/safeGT";
import type { ComposerCameraRefusal } from "../../lib/composerImages";

/**
 * Explains why Take Photo opened no camera. Denied access offers Settings, the only place iOS and
 * Android let it be granted again; a device without a camera (the iOS Simulator) points to the library.
 */
export function showComposerCameraRefusal(gt: SafeGTFn, refusal: ComposerCameraRefusal): void {
  if (refusal === "permission-denied") {
    Dialog.alert(
      gt("Camera access needed"),
      gt("Camera access was denied for this app. Open Settings to enable it."),
      [
        { text: gt("Cancel"), style: "cancel" },
        { text: gt("Open Settings"), onPress: () => void Linking.openSettings() },
      ],
    );
    return;
  }
  Dialog.alert(
    gt("Camera unavailable"),
    gt("This device has no camera to take a photo with. Choose one from your Photo Library instead."),
  );
}

