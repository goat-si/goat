import { requireOptionalNativeModule } from "expo";

/** What iOS Take Photo ended with (`GoatCameraCaptureModule.swift`); never a rejection. */
export type IosCameraCaptureOutcome =
  | {
      readonly status: "captured";
      readonly uri: string;
      readonly width: number;
      readonly height: number;
    }
  | { readonly status: "canceled" | "busy" | "denied" | "unavailable" }
  | { readonly status: "failed"; readonly message: string };

interface GoatCameraCaptureModule {
  readonly captureAsync: () => Promise<unknown>;
}

const SETTLED_STATUSES = new Set(["canceled", "busy", "denied", "unavailable"]);

function readOutcome(record: unknown): IosCameraCaptureOutcome {
  const value = (record ?? {}) as Record<string, unknown>;
  if (value.status === "captured" && typeof value.uri === "string" && value.uri.length > 0) {
    return {
      status: "captured",
      uri: value.uri,
      width: typeof value.width === "number" ? value.width : 0,
      height: typeof value.height === "number" ? value.height : 0,
    };
  }
  if (typeof value.status === "string" && SETTLED_STATUSES.has(value.status)) {
    return { status: value.status as "canceled" | "busy" | "denied" | "unavailable" };
  }
  return {
    status: "failed",
    message: typeof value.message === "string" && value.message ? value.message : "Could not open the camera.",
  };
}

/**
 * Opens the iOS camera through GOAT's presenter. A build without the module (an older native app
 * running a newer update) has no camera to offer; anything the bridge throws becomes `failed`.
 */
export async function captureIosCameraPhoto(): Promise<IosCameraCaptureOutcome> {
  const module = requireOptionalNativeModule<GoatCameraCaptureModule>("GoatCameraCapture");
  if (!module) return { status: "unavailable" };
  try {
    return readOutcome(await module.captureAsync());
  } catch (error) {
    return {
      status: "failed",
      message: error instanceof Error && error.message ? error.message : "Could not open the camera.",
    };
  }
}
