import { afterEach, expect, it, vi } from "vitest";
import { PreviewUrlNormalizationError } from "@goat2/shared/preview";

import { toastManager } from "../ui/toast";
import { reportPreviewAddressError } from "./previewAddressError";

afterEach(() => {
  vi.restoreAllMocks();
});

it("keeps URL normalization failures actionable", () => {
  const add = vi.spyOn(toastManager, "add").mockReturnValue("toast-id");
  reportPreviewAddressError(
    new PreviewUrlNormalizationError({ inputLength: 3, reason: "unsupported-protocol", protocol: "ftp:" }),
  );
  expect(add).toHaveBeenCalledWith(
    expect.objectContaining({
      title: "Could not open this address",
      description: "Enter an http or https URL.",
    }),
  );
});

it("does not expose raw desktop navigation errors in the toast", () => {
  const add = vi.spyOn(toastManager, "add").mockReturnValue("toast-id");
  reportPreviewAddressError(
    new Error(
      "Error invoking remote method 'desktop:preview-navigate': PreviewOperationError: Desktop preview operation failed: navigate.loadURL (tab secret-tab-id)",
    ),
  );
  const toast = add.mock.calls[0]?.[0];
  expect(toast).toEqual(
    expect.objectContaining({
      title: "Could not open this address",
      description: "An error occurred.",
    }),
  );
  expect(toast?.description).not.toContain("desktop:preview-navigate");
  expect(toast?.description).not.toContain("PreviewOperationError");
  expect(toast?.description).not.toContain("navigate.loadURL");
  expect(toast?.description).not.toContain("secret-tab-id");
});
