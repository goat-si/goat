import type { DevicePlatform } from "@goat2/contracts";

export type DeviceModelId = "iphone-18-pro" | "iphone-18-pro-max" | "ipad-pro-13-m5" | "iphone-duo";

export interface DeviceModelSource {
  readonly id: DeviceModelId;
  readonly url: string;
}

export interface DeviceAccessorySource {
  readonly id: "ipad-pro-13-m5-magic-keyboard";
  readonly modelId: "ipad-pro-13-m5";
  readonly url: string;
}

export type DeviceAssetSource = DeviceModelSource | DeviceAccessorySource;

export function resolveDeviceModelId(platform: DevicePlatform, name: string): DeviceModelId | null {
  if (platform !== "ios") return null;
  if (/^iPhone Duo$/i.test(name)) return "iphone-duo";
  if (/^iPhone 18 Pro Max$/i.test(name)) return "iphone-18-pro-max";
  if (/^iPhone 18 Pro$/i.test(name)) return "iphone-18-pro";
  if (/^(?:GOAT Dev iPad|iPad(?:\b.*|\d+,\d+))$/i.test(name)) return "ipad-pro-13-m5";
  const product = /^iPhone(\d+),(\d+)$/i.exec(name);
  if (product) {
    const major = Number(product[1]);
    const minor = Number(product[2]);
    if (major < 14 || (major === 14 && minor === 6)) return null;
    const large = new Set(["14,3", "14,8", "15,3", "15,5", "16,2", "17,2", "17,4", "18,2", "18,4"]);
    return large.has(`${major},${minor}`) ? "iphone-18-pro-max" : "iphone-18-pro";
  }
  if (/^GOAT Dev iPhone(?: Max| Plus)$/i.test(name) || /^iPhone (?:1[4-9]|[2-9]\d)(?: Pro Max| Plus)$/i.test(name)) return "iphone-18-pro-max";
  if (/^GOAT Dev iPhone$/i.test(name) || /^iPhone Air$/i.test(name) || /^iPhone (?:1[4-9]|[2-9]\d)(?:e| Air| Pro)?$/i.test(name)) return "iphone-18-pro";
  return null;
}

/** Each request owns its result. A cancelled or superseded parse must still release its resources. */
export function createDeviceModelSlot<
  T extends { dispose: () => void },
  Source extends DeviceAssetSource = DeviceModelSource,
>(options: {
  load: (source: Source, signal: AbortSignal) => Promise<T>;
  install: (model: T | null) => void;
  onError?: ((cause: unknown) => void) | undefined;
}) {
  let request: { source: Source; controller: AbortController } | null = null;
  let current: T | null = null;
  let disposed = false;
  const clear = () => {
    if (current) options.install(null);
    current?.dispose();
    current = null;
  };
  return {
    set(source: Source | null) {
      if (disposed) return;
      if (source?.id === request?.source.id && source?.url === request?.source.url) return;
      request?.controller.abort();
      request = null;
      clear();
      if (!source) return;
      const next = { source, controller: new AbortController() };
      request = next;
      void options.load(source, next.controller.signal).then(
        (model) => {
          if (disposed || request !== next) {
            model.dispose();
            return;
          }
          try {
            options.install(model);
            current = model;
          } catch (cause) {
            options.install(null);
            model.dispose();
            request = null;
            options.onError?.(cause);
          }
        },
        (cause: unknown) => {
          if (!disposed && request === next) {
            request = null;
            options.onError?.(cause);
          }
        },
      );
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      request?.controller.abort();
      request = null;
      clear();
    },
  };
}
