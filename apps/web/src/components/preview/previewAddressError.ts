import { t } from "gt-react";
import { isPreviewUrlNormalizationError } from "@goat2/client/runtime/shared/preview";
import { webT } from "../../i18n/index.ts";
import { toastManager } from "../ui/toast";
export function reportPreviewAddressError(error: unknown) {
  toastManager.add({
    type: "error",
    title: t("Could not open this address"),
    description: isPreviewUrlNormalizationError(error)
      ? webT("browser.addressRefused")
      : t("An error occurred."),
  });
}
