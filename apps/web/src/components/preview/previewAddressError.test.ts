import { afterEach, expect, it, vi } from "vitest";
import { PreviewUrlNormalizationError } from "@goat2/client/runtime/shared/preview";

import { toastManager } from "../ui/toast";
import { reportPreviewAddressError } from "./previewAddressError";

// reportPreviewAddressError calls gt-react's t() outside any rendered GTProvider. Run alone, nothing in the worker had
// set up GT's runtime (Cannot read I18nConfig before it has been initialized), so t() gives back its English source text.
vi.mock("gt-react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("gt-react")>()),
  t: (message: string) => message,
}));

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
