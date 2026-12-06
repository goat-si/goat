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
  type LayoutChangeEvent,
} from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import type { DeviceStreamRef } from "./DeviceStreamWebView";

const POLL_INTERVAL_MS = 600;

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
): { readonly x: number; readonly y: number } | null {
  if (
    !Number.isFinite(locationX) ||
    !Number.isFinite(locationY) ||
    layoutWidth <= 0 ||
    layoutHeight <= 0
  ) {
    return null;
  }
  return {
    x: Number(Math.max(0, Math.min(1, locationX / layoutWidth)).toFixed(4)),
    y: Number(Math.max(0, Math.min(1, locationY / layoutHeight)).toFixed(4)),
  };
}

function encodeBytesToBase64(bytes: Uint8Array): string {
  if (typeof Buffer !== "undefined") {
    return Buffer.from(bytes).toString("base64");
  }
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    const byte = bytes[i];
    if (byte !== undefined) binary += String.fromCharCode(byte);
  }
  return globalThis.btoa(binary);
}

async function fetchPhysicalIosScreenshot(
  url: string,
  authToken: string | null,
  credentials: boolean,
  signal: AbortSignal,
): Promise<{ readonly uri: string } | { readonly error: string }> {
  try {
    const headers: Record<string, string> = {};
    if (authToken) headers.authorization = `Bearer ${authToken}`;
    const response = await fetch(url, {
      method: "GET",
      headers,
      credentials: credentials ? "include" : "omit",
      signal,
    });
    if (!response.ok) {
      return { error: `Physical iOS preview unavailable (${response.status}).` };
    }
    const contentType = response.headers.get("content-type") ?? "image/png";
    const mime = contentType.split(";")[0]?.trim() || "image/png";
    const buffer = await response.arrayBuffer();
    const b64 = encodeBytesToBase64(new Uint8Array(buffer));
    return { uri: `data:${mime};base64,${b64}` };
  } catch (cause) {
    if (signal.aborted) return { error: "" };
    return {
      error: cause instanceof Error && cause.message.trim() ? cause.message : "Could not load physical iOS preview.",
    };
  }
}

async function postPhysicalIosAction(
  url: string,
  authToken: string | null,
  credentials: boolean,
  command: PhysicalIosActionCommand,
): Promise<void> {
  try {
    const headers: Record<string, string> = { "content-type": "application/json" };
    if (authToken) headers.authorization = `Bearer ${authToken}`;
    await fetch(url, {
      method: "POST",
      headers,
      credentials: credentials ? "include" : "omit",
      body: JSON.stringify({ command }),
    });
  } catch {
    // Next screenshot refresh reflects current device state.
  }
}

export function PhysicalIosDevicePreview({
  ref,
  httpBase,
  deviceId,
  authToken,
  query,
  credentials,
  background,
  onInputConnected,
}: {
  readonly ref?: Ref<DeviceStreamRef>;
  readonly httpBase: string;
  readonly deviceId: string;
  readonly authToken: string | null;
  readonly query?: Readonly<Record<string, string>>;
  readonly credentials: boolean;
  readonly background: string;
  readonly onInputConnected: (connected: boolean) => Promise<void>;
}) {
  const gt = useSafeGT();
  const [imageUri, setImageUri] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [layout, setLayout] = useState<{ readonly width: number; readonly height: number }>({
    width: 0,
    height: 0,
  });

  const screenshotUrl = physicalIosScreenshotUrl(httpBase, deviceId, query);
  const actUrl = physicalIosActUrl(httpBase, deviceId, query);

  const notifyConnected = useEffectEvent((connected: boolean) => {
    void onInputConnected(connected);
  });

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const controller = new AbortController();

    const poll = async () => {
      const result = await fetchPhysicalIosScreenshot(
        screenshotUrl,
        authToken,
        credentials,
        controller.signal,
      );
      if (!active) return;
      if ("uri" in result) {
        setImageUri(result.uri);
        setError(null);
        notifyConnected(true);
        timer = setTimeout(() => {
          void poll();
        }, POLL_INTERVAL_MS);
      } else if (result.error.length > 0) {
        setError(result.error);
        notifyConnected(false);
      }
    };

    void poll();
    return () => {
      active = false;
      controller.abort();
      if (timer !== null) clearTimeout(timer);
      notifyConnected(false);
    };
  }, [screenshotUrl, authToken, credentials, attempt]);

  useImperativeHandle(ref, () => ({
    home: () => {
      void postPhysicalIosAction(actUrl, authToken, credentials, {
        type: "button",
        name: "home",
      });
    },
    back: () => {},
    appSwitcher: () => {
      void postPhysicalIosAction(actUrl, authToken, credentials, {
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

  const handleTap = (event: GestureResponderEvent) => {
    const point = mapPhysicalIosTap(
      event.nativeEvent.locationX,
      event.nativeEvent.locationY,
      layout.width,
      layout.height,
    );
    if (point === null) return;
    void postPhysicalIosAction(actUrl, authToken, credentials, {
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
    </View>
  );
}
