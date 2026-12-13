import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import {
  useEffect,
  useEffectEvent,
  useImperativeHandle,
  useState,
  type Ref,
} from "react";
import {
  Image,
  Pressable,
  View,
  type GestureResponderEvent,
  type ImageLoadEvent,
  type LayoutChangeEvent,
} from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { penAwareFetch } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";
import { containImageRect } from "../browser/liveViewCoords";
import type { DeviceStreamRef } from "./DeviceStreamWebView";

const POLL_INTERVAL_MS = 600;
export const PHYSICAL_IOS_SCREENSHOT_TIMEOUT_MS = 10_000;
const BASE_RETRY_BACKOFF_MS = 1_000;
const MAX_RETRY_BACKOFF_MS = 10_000;

export function nextPhysicalIosRetryDelayMs(consecutiveErrors: number): number {
  const step = Math.max(0, Math.trunc(consecutiveErrors) - 1);
  return Math.min(MAX_RETRY_BACKOFF_MS, BASE_RETRY_BACKOFF_MS * 2 ** step);
}

function hostOriginFromBase(httpBase: string): string {
  const trimmed = httpBase.trim().replace(/\/+$/u, "");
  return trimmed.replace(/\/api\/device-hub$/iu, "");
}

function appendQuery(url: string, query?: Readonly<Record<string, string>>): string {
  if (!query) return url;
  const entries = Object.entries(query).filter(([, value]) => value.length > 0);
  if (entries.length === 0) return url;
  const search = new URLSearchParams(entries).toString();
  return `${url}${url.includes("?") ? "&" : "?"}${search}`;
}

export function physicalIosScreenshotUrl(
  httpBase: string,
  deviceId: string,
  query?: Readonly<Record<string, string>>,
): string {
  const base = hostOriginFromBase(httpBase);
  return appendQuery(
    `${base}/api/device/physical-ios/${encodeURIComponent(deviceId)}/screenshot`,
    query,
  );
}

export type PhysicalIosActionCommand =
  | { readonly type: "tap"; readonly x: number; readonly y: number }
  | { readonly type: "button"; readonly name: "home" }
  | {
      readonly type: "swipe";
      readonly x1: number;
      readonly y1: number;
      readonly x2: number;
      readonly y2: number;
      readonly durationMs: number;
    };

export function physicalIosActUrl(
  httpBase: string,
  deviceId: string,
  query?: Readonly<Record<string, string>>,
): string {
  const base = hostOriginFromBase(httpBase);
  return appendQuery(
    `${base}/api/device/physical-ios/${encodeURIComponent(deviceId)}/act`,
    query,
  );
}

export function mapPhysicalIosTap(
  locationX: number,
  locationY: number,
  layoutWidth: number,
  layoutHeight: number,
  imageWidth?: number,
  imageHeight?: number,
): { readonly x: number; readonly y: number } | null {
  if (!Number.isFinite(locationX) || !Number.isFinite(locationY)) {
    return null;
  }
  const rect = containImageRect(layoutWidth, layoutHeight, imageWidth, imageHeight);
  if (rect === null || rect.width <= 0 || rect.height <= 0) {
    return null;
  }
  return {
    x: Number(Math.max(0, Math.min(1, (locationX - rect.x) / rect.width)).toFixed(4)),
    y: Number(Math.max(0, Math.min(1, (locationY - rect.y) / rect.height)).toFixed(4)),
  };
}

function readUint16BE(bytes: Uint8Array, offset: number): number {
  return ((bytes[offset] ?? 0) << 8) | (bytes[offset + 1] ?? 0);
}

function readUint32BE(bytes: Uint8Array, offset: number): number {
  return (
    (((bytes[offset] ?? 0) << 24) >>> 0) +
    (((bytes[offset + 1] ?? 0) << 16) >>> 0) +
    (((bytes[offset + 2] ?? 0) << 8) >>> 0) +
    (bytes[offset + 3] ?? 0)
  );
}

/** Extracts natural width/height from PNG IHDR or JPEG SOF markers when available. */
export function parsePhysicalIosImageDimensions(
  bytes: Uint8Array,
): { readonly width: number; readonly height: number } | null {
  if (
    bytes.length >= 24 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[12] === 0x49 &&
    bytes[13] === 0x48 &&
    bytes[14] === 0x44 &&
    bytes[15] === 0x52
  ) {
    const width = readUint32BE(bytes, 16);
    const height = readUint32BE(bytes, 20);
    return width > 0 && height > 0 ? { width, height } : null;
  }
  if (bytes.length >= 4 && bytes[0] === 0xff && bytes[1] === 0xd8) {
    let offset = 2;
    while (offset + 4 <= bytes.length) {
      if (bytes[offset] !== 0xff) {
        offset += 1;
        continue;
      }
      const marker = bytes[offset + 1] ?? 0;
      if (marker === 0xd9 || marker === 0xda) break;
      if (marker === 0x00 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd8)) {
        offset += 2;
        continue;
      }
      if (offset + 4 > bytes.length) break;
      const segmentLength = readUint16BE(bytes, offset + 2);
      if (segmentLength < 2 || offset + 2 + segmentLength > bytes.length) break;
      if (
        (marker >= 0xc0 && marker <= 0xc3) ||
        (marker >= 0xc5 && marker <= 0xc7) ||
        (marker >= 0xc9 && marker <= 0xcb) ||
        (marker >= 0xcd && marker <= 0xcf)
      ) {
        if (segmentLength >= 7) {
          const height = readUint16BE(bytes, offset + 5);
          const width = readUint16BE(bytes, offset + 7);
          if (width > 0 && height > 0) return { width, height };
        }
        break;
      }
      offset += 2 + segmentLength;
    }
  }
  return null;
}

const BASE64_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_CHUNK_BYTES = 16_383; // Multiple of 3 for padding-free intermediate slices.

/** Fast chunked RFC 4648 Base64 encoder that avoids O(N^2) string concatenation on Hermes. */
export function encodeBytesToBase64(bytes: Uint8Array): string {
  if (typeof Buffer !== "undefined") {
    return Buffer.from(bytes).toString("base64");
  }
  if (bytes.length === 0) return "";
  const chunks: string[] = [];
  for (let start = 0; start < bytes.length; start += BASE64_CHUNK_BYTES) {
    const end = Math.min(bytes.length, start + BASE64_CHUNK_BYTES);
    const out: string[] = [];
    for (let i = start; i < end; i += 3) {
      const a = bytes[i] ?? 0;
      const b = i + 1 < end ? (bytes[i + 1] ?? 0) : 0;
      const c = i + 2 < end ? (bytes[i + 2] ?? 0) : 0;
      const triplet = (a << 16) | (b << 8) | c;
      out.push(
        BASE64_ALPHABET.charAt((triplet >> 18) & 63),
        BASE64_ALPHABET.charAt((triplet >> 12) & 63),
        i + 1 < end ? BASE64_ALPHABET.charAt((triplet >> 6) & 63) : "=",
        i + 2 < end ? BASE64_ALPHABET.charAt(triplet & 63) : "=",
      );
    }
    chunks.push(out.join(""));
  }
  return chunks.join("");
}

type PhysicalIosFetchTransport = (
  url: string,
  init: RequestInit | undefined,
  timeoutMs: number,
) => Promise<Response>;

function createPhysicalIosTransport(options: {
  readonly environmentId?: EnvironmentId | undefined;
  readonly target?: Goat2PenConnectionTarget | undefined;
  readonly fetchImpl?: typeof fetch | undefined;
}): PhysicalIosFetchTransport {
  if (options.fetchImpl !== undefined) {
    const customFetch = options.fetchImpl;
    return (url, init) => customFetch(url, init);
  }
  return (url, init, timeoutMs) =>
    penAwareFetch(url, init, globalThis.fetch, {
      ...(options.target !== undefined ? { target: options.target } : {}),
      ...(options.environmentId !== undefined ? { environmentId: options.environmentId } : {}),
      timeoutMs,
    });
}

async function fetchPhysicalIosScreenshot(
  url: string,
  authToken: string | null,
  credentials: boolean,
  signal: AbortSignal,
  transport: PhysicalIosFetchTransport,
  timeoutMs: number = PHYSICAL_IOS_SCREENSHOT_TIMEOUT_MS,
): Promise<
  | { readonly uri: string; readonly width?: number; readonly height?: number }
  | { readonly error: string; readonly status?: number }
> {
  const requestController = new AbortController();
  let timedOut = false;
  const onParentAbort = () => requestController.abort();
  if (signal.aborted) {
    return { error: "" };
  }
  signal.addEventListener("abort", onParentAbort, { once: true });
  const timeoutHandle = setTimeout(() => {
    timedOut = true;
    requestController.abort();
  }, timeoutMs);
  try {
    const headers: Record<string, string> = {};
    if (authToken) headers.authorization = `Bearer ${authToken}`;
    const response = await transport(
      url,
      {
        method: "GET",
        headers,
        credentials: credentials ? "include" : "omit",
        signal: requestController.signal,
      },
      timeoutMs,
    );
    if (!response.ok) {
      return {
        error: `Physical iOS preview unavailable (${response.status}).`,
        status: response.status,
      };
    }
    const contentType = response.headers.get("content-type") ?? "image/png";
    const mime = contentType.split(";")[0]?.trim() || "image/png";
    const buffer = await response.arrayBuffer();
    const bytes = new Uint8Array(buffer);
    const dims = parsePhysicalIosImageDimensions(bytes);
    const b64 = encodeBytesToBase64(bytes);
    return {
      uri: `data:${mime};base64,${b64}`,
      ...(dims !== null ? { width: dims.width, height: dims.height } : {}),
    };
  } catch (cause) {
    if (signal.aborted) return { error: "" };
    if (timedOut) {
      return { error: "Physical iOS preview timed out." };
    }
    return {
      error:
        cause instanceof Error && cause.message.trim()
          ? cause.message
          : "Could not load physical iOS preview.",
    };
  } finally {
    clearTimeout(timeoutHandle);
    signal.removeEventListener("abort", onParentAbort);
  }
}

async function postPhysicalIosAction(
  url: string,
  authToken: string | null,
  credentials: boolean,
  command: PhysicalIosActionCommand,
  transport: PhysicalIosFetchTransport,
): Promise<void> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (authToken) headers.authorization = `Bearer ${authToken}`;
  const response = await transport(
    url,
    {
      method: "POST",
      headers,
      credentials: credentials ? "include" : "omit",
      body: JSON.stringify({ command }),
    },
    PHYSICAL_IOS_SCREENSHOT_TIMEOUT_MS,
  );
  if (!response.ok) {
    const err = new Error(`HTTP ${response.status}`) as Error & { status?: number };
    err.status = response.status;
    throw err;
  }
}

export function PhysicalIosDevicePreview({
  ref,
  environmentId,
  target,
  fetchImpl,
  httpBase,
  deviceId,
  authToken,
  query,
  credentials,
  background,
  onUnauthorized,
  onInputConnected,
}: {
  readonly ref?: Ref<DeviceStreamRef>;
  readonly environmentId?: EnvironmentId;
  readonly target?: Goat2PenConnectionTarget;
  readonly fetchImpl?: typeof fetch;
  readonly httpBase: string;
  readonly deviceId: string;
  readonly authToken: string | null;
  readonly query?: Readonly<Record<string, string>>;
  readonly credentials: boolean;
  readonly background: string;
  readonly onUnauthorized?: () => Promise<void> | void;
  readonly onInputConnected: (connected: boolean) => Promise<void>;
}) {
  const gt = useSafeGT();
  const [imageUri, setImageUri] = useState<string | null>(null);
  const [imageSize, setImageSize] = useState<{
    readonly width: number;
    readonly height: number;
  } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [layout, setLayout] = useState<{ readonly width: number; readonly height: number }>({
    width: 0,
    height: 0,
  });

  const screenshotUrl = physicalIosScreenshotUrl(httpBase, deviceId, query);
  const actUrl = physicalIosActUrl(httpBase, deviceId, query);
  const transport = createPhysicalIosTransport({ environmentId, target, fetchImpl });

  const notifyConnected = useEffectEvent((connected: boolean) => {
    void onInputConnected(connected);
  });
  const notifyUnauthorized = useEffectEvent(() => {
    void onUnauthorized?.();
  });

  const sendAction = (command: PhysicalIosActionCommand) => {
    void postPhysicalIosAction(actUrl, authToken, credentials, command, transport).then(
      () => setActionError(false),
      (cause: unknown) => {
        setActionError(true);
        const status =
          typeof cause === "object" && cause !== null && "status" in cause
            ? (cause as { status?: unknown }).status
            : undefined;
        if (status === 401 || status === 403) {
          notifyUnauthorized();
        }
      },
    );
  };

  useEffect(() => {
    let active = true;
    let consecutiveErrors = 0;
    let unauthorizedRefreshed = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const controller = new AbortController();
    const pollTransport = createPhysicalIosTransport({ environmentId, target, fetchImpl });

    const poll = async () => {
      const result = await fetchPhysicalIosScreenshot(
        screenshotUrl,
        authToken,
        credentials,
        controller.signal,
        pollTransport,
      );
      if (!active) return;
      if ("uri" in result) {
        consecutiveErrors = 0;
        unauthorizedRefreshed = false;
        setImageUri(result.uri);
        if (result.width !== undefined && result.height !== undefined) {
          setImageSize({ width: result.width, height: result.height });
        }
        setError(null);
        notifyConnected(true);
        timer = setTimeout(() => {
          void poll();
        }, POLL_INTERVAL_MS);
      } else if (result.error.length > 0) {
        consecutiveErrors += 1;
        setError(result.error);
        notifyConnected(false);
        if ((result.status === 401 || result.status === 403) && !unauthorizedRefreshed) {
          unauthorizedRefreshed = true;
          notifyUnauthorized();
        }
        const retryDelay = nextPhysicalIosRetryDelayMs(consecutiveErrors);
        timer = setTimeout(() => {
          void poll();
        }, retryDelay);
      }
    };

    void poll();
    return () => {
      active = false;
      controller.abort();
      if (timer !== null) clearTimeout(timer);
      notifyConnected(false);
    };
  }, [screenshotUrl, authToken, credentials, attempt, environmentId, target, fetchImpl]);

  useImperativeHandle(ref, () => ({
    home: () => {
      sendAction({ type: "button", name: "home" });
    },
    back: () => {},
    appSwitcher: () => {
      sendAction({
        type: "swipe",
        x1: 0.5,
        y1: 0.98,
        x2: 0.5,
        y2: 0.55,
        durationMs: 450,
      });
    },
    rotate: () => {},
  }));

  const handleLayout = (event: LayoutChangeEvent) => {
    const { width, height } = event.nativeEvent.layout;
    if (width > 0 && height > 0) setLayout({ width, height });
  };

  const handleImageLoad = (event: ImageLoadEvent) => {
    const source = event.nativeEvent?.source;
    if (
      source !== undefined &&
      typeof source.width === "number" &&
      typeof source.height === "number" &&
      source.width > 0 &&
      source.height > 0
    ) {
      setImageSize({ width: source.width, height: source.height });
    }
  };

  const handleTap = (event: GestureResponderEvent) => {
    const point = mapPhysicalIosTap(
      event.nativeEvent.locationX,
      event.nativeEvent.locationY,
      layout.width,
      layout.height,
      imageSize?.width,
      imageSize?.height,
    );
    if (point === null) return;
    sendAction({
      type: "tap",
      x: point.x,
      y: point.y,
    });
  };

  return (
    <View
      testID="physical-ios-device-preview"
      className="flex-1 items-center justify-center px-3 py-2"
      style={{ backgroundColor: background }}
    >
      {imageUri !== null ? (
        <Pressable
          testID="physical-ios-device-viewport"
          onPress={handleTap}
          onLayout={handleLayout}
          className="h-full w-full items-center justify-center"
        >
          <Image
            testID="physical-ios-device-image"
            source={{ uri: imageUri }}
            resizeMode="contain"
            onLoad={handleImageLoad}
            style={{ width: "100%", height: "100%" }}
          />
        </Pressable>
      ) : error !== null ? (
        <View className="items-center gap-4 px-6">
          <AppText
            testID="physical-ios-device-error"
            selectable
            className="text-center text-sm text-foreground-muted"
          >
            {error}
          </AppText>
          <Button
            label={gt("Retry")}
            tone="secondary"
            onPress={() => {
              setError(null);
              setAttempt((value) => value + 1);
            }}
          />
        </View>
      ) : (
        <View className="items-center gap-3">
          <AppActivityIndicator colorClassName="accent-icon" />
          <AppText className="text-sm text-foreground-muted">{gt("Connecting to device...")}</AppText>
        </View>
      )}
      {((imageUri !== null && error !== null) || actionError) && (
        <View className="absolute bottom-2 left-3 right-3 gap-2">
          {imageUri !== null && error !== null && (
            <View
              testID="physical-ios-device-stalled"
              className="flex-row items-center justify-between gap-2 rounded-md bg-subtle px-3 py-2"
            >
              <AppText
                accessibilityRole="alert"
                accessibilityLiveRegion="polite"
                className="flex-1 text-xs text-foreground-muted"
              >
                {error}
              </AppText>
              <Button
                label={gt("Retry")}
                tone="secondary"
                onPress={() => {
                  setError(null);
                  notifyUnauthorized();
                  setAttempt((value) => value + 1);
                }}
              />
            </View>
          )}
          {actionError && (
            <View className="items-center rounded-md bg-subtle px-3 py-2">
              <AppText
                testID="physical-ios-action-error"
                accessibilityRole="alert"
                accessibilityLiveRegion="polite"
                className="text-center text-sm text-foreground"
              >
                {gt("Could not send device action. Try again.")}
              </AppText>
            </View>
          )}
        </View>
      )}
    </View>
  );
}
