// WebAuthn / Passkeys support for the built-in browser ("persist:goat2-browser"):
// Ported from GOAT v1 apps/desktop/src/preview/Passkeys.ts:1-213 and PasskeyBackend.ts:1-18
// to plain TypeScript with injectable dependencies (matching BrowserPermissions.ts style),
// zero Effect/Schema dependencies, and full Electron 45 WebAuthn + guest-bridge security invariants.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import type * as Electron from "electron";

import { PASSKEY_CREATE_CHANNEL, PASSKEY_GET_CHANNEL } from "./GuestProtocol.ts";

export type PasskeyCeremonyResult =
  | { readonly success: true; readonly credential: unknown }
  | { readonly success: false; readonly error: string };

export interface PasskeyCeremonyContext {
  /** The committed origin of the frame that asked; never the page's own claim. */
  readonly origin: string;
  readonly nativeWindowHandle: Buffer;
}

export interface PasskeyBackend {
  readonly create: (
    publicKey: Readonly<Record<string, unknown>>,
    context: PasskeyCeremonyContext,
  ) => Promise<PasskeyCeremonyResult>;
  readonly get: (
    publicKey: Readonly<Record<string, unknown>>,
    context: PasskeyCeremonyContext,
  ) => Promise<PasskeyCeremonyResult>;
}

export interface PasskeyPackageMetadata {
  readonly touchIdKeychainAccessGroup?: string;
  readonly browserPasskeys?: boolean;
}

export interface PreviewPasskeysStatus {
  readonly configured: boolean;
  readonly bridgeEnabled: boolean;
  readonly platform: NodeJS.Platform;
}

/** Structurally compatible with Electron.WebAuthnAccount. */
export interface WebAuthnAccountInfo {
  readonly credentialId: string;
  readonly displayName?: string | undefined;
  readonly name?: string | undefined;
  readonly userHandle?: string | undefined;
}

/** Minimal WebFrameMain shape used for frame identity, committed origin, and liveness checks. */
export interface PasskeyWebFrameLike {
  readonly origin: string;
  isDestroyed(): boolean;
}

/** Structurally compatible with Electron.SelectWebauthnAccountDetails. */
export interface SelectWebauthnAccountDetails<
  TFrame extends PasskeyWebFrameLike = PasskeyWebFrameLike,
> {
  readonly relyingPartyId: string;
  readonly accounts: ReadonlyArray<WebAuthnAccountInfo>;
  readonly frame: TFrame | null;
}

/** Structurally compatible with Electron.Session for `select-webauthn-account`. */
export interface PasskeySessionLike {
  on(
    event: "select-webauthn-account",
    listener: (
      event: unknown,
      details: SelectWebauthnAccountDetails,
      callback: (credentialId?: string | null) => void,
    ) => void,
  ): unknown;
}

export interface PasskeyIpcInvokeEventLike {
  readonly senderFrame: PasskeyWebFrameLike | null;
}

export interface PasskeyIpcLike {
  handle(
    channel: string,
    listener: (
      event: PasskeyIpcInvokeEventLike,
      publicKey: unknown,
    ) => Promise<PasskeyCeremonyResult>,
  ): void;
  removeHandler(channel: string): void;
}

/** Structurally compatible with Electron.WebContents for guest passkey bridge attachment. */
export interface PasskeyGuestLike {
  readonly mainFrame: PasskeyWebFrameLike | null;
  readonly hostWebContents: unknown;
  isFocused(): boolean;
  readonly ipc: PasskeyIpcLike;
}

export interface PasskeyWindowLike {
  isDestroyed(): boolean;
  getNativeWindowHandle(): Buffer;
}

export interface PasskeyOwnerWebContentsLike {
  readonly hostWebContents?: unknown;
}

export interface PasskeyMessageBoxOptions {
  readonly type: "none";
  readonly message: string;
  readonly detail: string;
  readonly buttons: string[];
  readonly cancelId: number;
  readonly defaultId: number;
  readonly noLink: true;
}

export interface PasskeyMessageBoxResult {
  readonly response: number;
}

export interface PasskeyShowMessageBox<TWindow extends PasskeyWindowLike = PasskeyWindowLike> {
  (window: TWindow, options: PasskeyMessageBoxOptions): Promise<PasskeyMessageBoxResult>;
  (options: PasskeyMessageBoxOptions): Promise<PasskeyMessageBoxResult>;
}

export interface ConfigureWebAuthnOptionsLike {
  readonly touchID: {
    readonly keychainAccessGroup: string;
  };
}

export interface PreviewPasskeysController {
  readonly bridgeEnabled: boolean;
  readonly status: () => PreviewPasskeysStatus;
  readonly configure: () => boolean;
  readonly installSessionHandlers: (session: PasskeySessionLike) => void;
  readonly attachGuest: (guest: PasskeyGuestLike) => () => void;
}

export interface ReadPasskeyPackageMetadataOptions {
  readonly platform: NodeJS.Platform;
  readonly isPackaged: boolean;
  readonly appRoot: string;
  readonly readFile?: (filePath: string) => string;
  readonly joinPath?: (...parts: ReadonlyArray<string>) => string;
}

export interface ChooseWebAuthnAccountDeps<TWindow extends PasskeyWindowLike = PasskeyWindowLike> {
  readonly showMessageBox: PasskeyShowMessageBox<TWindow>;
  readonly fromFrame?: (frame: PasskeyWebFrameLike) => PasskeyOwnerWebContentsLike | undefined;
  readonly fromWebContents?: (contents: unknown) => TWindow | null;
}

export interface CreatePreviewPasskeysOptions<
  TWindow extends PasskeyWindowLike = PasskeyWindowLike,
> {
  readonly platform?: NodeJS.Platform;
  readonly metadata?: PasskeyPackageMetadata | undefined;
  readonly backend?: PasskeyBackend | undefined;
  readonly resolveBackend?: (platform: NodeJS.Platform) => PasskeyBackend | undefined;
  readonly configureWebAuthn?: ((options: ConfigureWebAuthnOptionsLike) => void) | undefined;
  readonly showMessageBox: PasskeyShowMessageBox<TWindow>;
  readonly fromFrame?: (frame: PasskeyWebFrameLike) => PasskeyOwnerWebContentsLike | undefined;
  readonly fromWebContents?: (contents: unknown) => TWindow | null;
  readonly warn?: (message: string, cause?: unknown) => void;
  readonly setTimeout?: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout?: (handle: unknown) => void;
}

export interface ElectronPasskeysAppLike {
  readonly isPackaged?: boolean;
  readonly getAppPath?: () => string;
  readonly configureWebAuthn?: (options: ConfigureWebAuthnOptionsLike) => void;
}

export interface ElectronPasskeysDialogLike {
  readonly showMessageBox: PasskeyShowMessageBox<Electron.BrowserWindow>;
}

export interface ElectronPasskeysBrowserWindowLike {
  readonly fromWebContents: (webContents: Electron.WebContents) => Electron.BrowserWindow | null;
}

export interface ElectronPasskeysWebContentsLike {
  readonly fromFrame: (frame: Electron.WebFrameMain) => Electron.WebContents | undefined;
}

export interface ElectronPreviewPasskeysOptions {
  readonly app?: ElectronPasskeysAppLike;
  readonly dialog?: ElectronPasskeysDialogLike;
  readonly BrowserWindow?: ElectronPasskeysBrowserWindowLike;
  readonly webContents?: ElectronPasskeysWebContentsLike;
  readonly platform?: NodeJS.Platform;
  readonly isPackaged?: boolean;
  readonly appRoot?: string;
  readonly readFile?: (filePath: string) => string;
  readonly metadata?: PasskeyPackageMetadata | undefined;
  readonly backend?: PasskeyBackend | undefined;
  readonly resolveBackend?: (platform: NodeJS.Platform) => PasskeyBackend | undefined;
  readonly warn?: (message: string, cause?: unknown) => void;
  readonly log?: (line: string) => void;
  readonly setTimeout?: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout?: (handle: unknown) => void;
}

export const PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS = 10 * 60 * 1000;
export const PASSKEY_NATIVE_MAX_TIMEOUT_MS = 60 * 60 * 1000;
export const PASSKEY_DEADLINE_MARGIN_MS = 5_000;

const NOT_ALLOWED: PasskeyCeremonyResult = { success: false, error: "NotAllowedError" };
const TYPE_ERROR: PasskeyCeremonyResult = { success: false, error: "TypeError" };

const isPlainObject = (value: unknown): value is Readonly<Record<string, unknown>> => {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
};

const parsePasskeyPackageMetadataJson = (raw: string): PasskeyPackageMetadata | undefined => {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return undefined;
  }
  if (!isPlainObject(parsed)) return undefined;
  const section = parsed.goatWebAuthn;
  if (section === undefined) return undefined;
  if (!isPlainObject(section)) return undefined;

  const rawGroup = section.touchIdKeychainAccessGroup;
  if (rawGroup !== undefined && typeof rawGroup !== "string") return undefined;
  const rawBridge = section.browserPasskeys;
  if (rawBridge !== undefined && typeof rawBridge !== "boolean") return undefined;

  const touchIdKeychainAccessGroup =
    typeof rawGroup === "string" && rawGroup.length > 0 ? rawGroup : undefined;

  return {
    ...(touchIdKeychainAccessGroup !== undefined ? { touchIdKeychainAccessGroup } : {}),
    ...(rawBridge !== undefined ? { browserPasskeys: rawBridge } : {}),
  };
};

/**
 * Reads `goatWebAuthn` metadata from `<appRoot>/package.json` only on packaged macOS builds,
 * matching GOAT 1 `Passkeys.ts:120-129`. Missing or malformed JSON safely yields `undefined`.
 */
export const readPasskeyPackageMetadata = (
  options: ReadPasskeyPackageMetadataOptions,
): PasskeyPackageMetadata | undefined => {
  if (options.platform !== "darwin" || !options.isPackaged) return undefined;
  const joinPath = options.joinPath ?? join;
  const readFile = options.readFile ?? ((filePath: string) => readFileSync(filePath, "utf8"));
  try {
    const raw = readFile(joinPath(options.appRoot, "package.json"));
    return parsePasskeyPackageMetadataJson(raw);
  } catch {
    return undefined;
  }
};

export const accountLabel = (account: WebAuthnAccountInfo): string =>
  account.displayName && account.name && account.displayName !== account.name
    ? `${account.displayName} (${account.name})`
    : account.name || account.displayName || "Unnamed passkey";

// macOS refuses *.localhost even though Chromium trusts it.
export const isTrustworthyOrigin = (origin: string): boolean => {
  if (!URL.canParse(origin)) return false;
  const { protocol, hostname } = new URL(origin);
  return (
    protocol === "https:" ||
    (protocol === "http:" &&
      (hostname === "localhost" || hostname === "127.0.0.1" || hostname === "[::1]"))
  );
};

// Native ceremonies can remain unsettled; match its deadline clamp with a margin.
export const ceremonyDeadline = (timeout: unknown): number =>
  (typeof timeout === "number" && Number.isFinite(timeout) && timeout > 0
    ? Math.min(timeout, PASSKEY_NATIVE_MAX_TIMEOUT_MS)
    : PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS) + PASSKEY_DEADLINE_MARGIN_MS;

const ownerWindow = <TWindow extends PasskeyWindowLike>(
  frame: PasskeyWebFrameLike | null,
  deps: Pick<ChooseWebAuthnAccountDeps<TWindow>, "fromFrame" | "fromWebContents">,
): TWindow | null => {
  if (!frame || !deps.fromFrame || !deps.fromWebContents) return null;
  let contents: PasskeyOwnerWebContentsLike | undefined;
  try {
    contents = deps.fromFrame(frame);
  } catch {
    return null;
  }
  const owner = contents?.hostWebContents ?? contents;
  if (owner === null || owner === undefined) return null;
  try {
    const win = deps.fromWebContents(owner);
    return win && !win.isDestroyed() ? win : null;
  } catch {
    return null;
  }
};

export const chooseWebAuthnAccount = async <TWindow extends PasskeyWindowLike = PasskeyWindowLike>(
  details: SelectWebauthnAccountDetails,
  deps: ChooseWebAuthnAccountDeps<TWindow>,
): Promise<string | undefined> => {
  if (details.accounts.length === 0) return undefined;
  // The Touch ID prompt that follows already asks the user to confirm.
  if (details.accounts.length === 1) return details.accounts[0]?.credentialId;

  const options: PasskeyMessageBoxOptions = {
    type: "none",
    message: "Choose a passkey",
    detail: details.relyingPartyId,
    buttons: [...details.accounts.map(accountLabel), "Cancel"],
    cancelId: details.accounts.length,
    defaultId: 0,
    noLink: true,
  };
  const parent = ownerWindow(details.frame, deps);
  const { response } = parent
    ? await deps.showMessageBox(parent, options)
    : await deps.showMessageBox(options);
  return details.accounts[response]?.credentialId;
};

const withDeadline = (
  ceremony: Promise<PasskeyCeremonyResult>,
  milliseconds: number,
  setTimeoutFn: (callback: () => void, delayMs: number) => unknown,
  clearTimeoutFn: (handle: unknown) => void,
): Promise<PasskeyCeremonyResult> => {
  let timer: unknown = undefined;
  const deadline = new Promise<PasskeyCeremonyResult>((resolve) => {
    timer = setTimeoutFn(() => resolve(NOT_ALLOWED), milliseconds);
  });
  return Promise.race([ceremony, deadline]).finally(() => {
    if (timer !== undefined) {
      clearTimeoutFn(timer);
      timer = undefined;
    }
  });
};

export const createPreviewPasskeys = <TWindow extends PasskeyWindowLike = PasskeyWindowLike>(
  options: CreatePreviewPasskeysOptions<TWindow>,
): PreviewPasskeysController => {
  const platform = options.platform ?? process.platform;
  const metadata = options.metadata;
  const keychainAccessGroup =
    metadata?.touchIdKeychainAccessGroup && metadata.touchIdKeychainAccessGroup.length > 0
      ? metadata.touchIdKeychainAccessGroup
      : undefined;
  const backend: PasskeyBackend | undefined =
    options.backend !== undefined
      ? metadata?.browserPasskeys === false
        ? undefined
        : options.backend
      : metadata?.browserPasskeys === true
        ? options.resolveBackend?.(platform)
        : undefined;
  const bridgeEnabled = backend !== undefined;
  const warn =
    options.warn ?? ((message: string, cause?: unknown) => console.warn(message, cause));
  const setTimeoutFn = options.setTimeout ?? ((cb: () => void, ms: number) => setTimeout(cb, ms));
  const clearTimeoutFn =
    options.clearTimeout ??
    ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));

  const accountPickerDeps: ChooseWebAuthnAccountDeps<TWindow> = {
    showMessageBox: options.showMessageBox,
    ...(options.fromFrame !== undefined ? { fromFrame: options.fromFrame } : {}),
    ...(options.fromWebContents !== undefined ? { fromWebContents: options.fromWebContents } : {}),
  };

  const sessionsWithHandlers = new WeakSet<PasskeySessionLike>();
  let configured = false;

  const status = (): PreviewPasskeysStatus => ({
    configured,
    bridgeEnabled,
    platform,
  });

  const configure = (): boolean => {
    if (keychainAccessGroup === undefined || typeof options.configureWebAuthn !== "function") {
      return false;
    }
    try {
      options.configureWebAuthn({ touchID: { keychainAccessGroup } });
      configured = true;
      return true;
    } catch (cause: unknown) {
      warn(
        `Failed to enable Touch ID passkeys for the in-app browser (keychain group ${keychainAccessGroup}).`,
        cause,
      );
      return false;
    }
  };

  const installSessionHandlers = (session: PasskeySessionLike): void => {
    if (sessionsWithHandlers.has(session)) return;
    sessionsWithHandlers.add(session);
    session.on("select-webauthn-account", (_event, details, callback) => {
      // The request stays pending until the callback runs, so it must run exactly once.
      let settled = false;
      const settleOnce = (credentialId?: string): void => {
        if (settled) return;
        settled = true;
        callback(credentialId);
      };
      if (details.accounts.length === 0) {
        settleOnce(undefined);
        return;
      }
      if (details.accounts.length === 1) {
        settleOnce(details.accounts[0]?.credentialId);
        return;
      }
      void Promise.resolve()
        .then(() => chooseWebAuthnAccount(details, accountPickerDeps))
        .then(
          (credentialId) => settleOnce(credentialId),
          () => settleOnce(undefined),
        );
    });
  };

  const attachGuest = (guest: PasskeyGuestLike): (() => void) => {
    if (backend === undefined) return () => {};
    let ceremonyPending = false;

    const serve = async (
      event: PasskeyIpcInvokeEventLike,
      publicKey: unknown,
      ceremony: (
        validatedPublicKey: Readonly<Record<string, unknown>>,
        context: PasskeyCeremonyContext,
      ) => Promise<PasskeyCeremonyResult>,
    ): Promise<PasskeyCeremonyResult> => {
      // Only the guest's main frame runs the bridge preload.
      const frame = event.senderFrame;
      if (!frame || frame.isDestroyed() || frame !== guest.mainFrame) return NOT_ALLOWED;

      // The page shares the preload's JS world; read the frame's committed origin before any await/navigation.
      const origin = frame.origin;
      if (!isTrustworthyOrigin(origin) || ceremonyPending || !guest.isFocused()) {
        return NOT_ALLOWED;
      }

      if (!isPlainObject(publicKey)) {
        return TYPE_ERROR;
      }

      let host: TWindow | null = null;
      if (
        guest.hostWebContents !== null &&
        guest.hostWebContents !== undefined &&
        options.fromWebContents !== undefined
      ) {
        try {
          host = options.fromWebContents(guest.hostWebContents);
        } catch {
          host = null;
        }
      }
      if (!host || host.isDestroyed()) return NOT_ALLOWED;

      ceremonyPending = true;
      try {
        const nativeWindowHandle = host.getNativeWindowHandle();
        const result = await withDeadline(
          Promise.resolve().then(() => ceremony(publicKey, { origin, nativeWindowHandle })),
          ceremonyDeadline(publicKey.timeout),
          setTimeoutFn,
          clearTimeoutFn,
        );
        // A credential minted for a document that navigated away belongs to nobody.
        const sameDocument =
          !frame.isDestroyed() && frame === guest.mainFrame && frame.origin === origin;
        return sameDocument ? result : NOT_ALLOWED;
      } catch {
        return NOT_ALLOWED;
      } finally {
        ceremonyPending = false;
      }
    };

    const detach = (): void => {
      guest.ipc.removeHandler(PASSKEY_CREATE_CHANNEL);
      guest.ipc.removeHandler(PASSKEY_GET_CHANNEL);
    };
    detach();
    guest.ipc.handle(PASSKEY_CREATE_CHANNEL, (event, publicKey) =>
      serve(event, publicKey, (validated, context) => backend.create(validated, context)),
    );
    guest.ipc.handle(PASSKEY_GET_CHANNEL, (event, publicKey) =>
      serve(event, publicKey, (validated, context) => backend.get(validated, context)),
    );
    return detach;
  };

  return {
    bridgeEnabled,
    status,
    configure,
    installSessionHandlers,
    attachGuest,
  };
};

interface LoadedElectronModule {
  readonly app?: ElectronPasskeysAppLike;
  readonly dialog?: ElectronPasskeysDialogLike;
  readonly BrowserWindow?: ElectronPasskeysBrowserWindowLike;
  readonly webContents?: ElectronPasskeysWebContentsLike;
}

const isRecordObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null;

const loadElectronModule = (): LoadedElectronModule => {
  try {
    const requireFn = createRequire(import.meta.url);
    const loaded: unknown = requireFn("electron");
    if (!isRecordObject(loaded)) return {};
    return loaded as LoadedElectronModule;
  } catch {
    return {};
  }
};

const fallbackShowMessageBox: PasskeyShowMessageBox<Electron.BrowserWindow> = async () => ({
  response: -1,
});

/**
 * Convenience factory wired to Electron's `app`, `dialog`, `BrowserWindow`, `webContents`,
 * and `node:fs` `readFileSync` (reading `package.json` only on packaged macOS builds).
 * Accepts optional injected Electron objects and explicit `metadata` / `backend` overrides.
 */
export const createElectronPreviewPasskeys = (
  options: ElectronPreviewPasskeysOptions = {},
): PreviewPasskeysController => {
  const needsElectron =
    options.app === undefined ||
    options.dialog === undefined ||
    options.BrowserWindow === undefined ||
    options.webContents === undefined;
  const loaded = needsElectron ? loadElectronModule() : {};

  const electronApp = options.app ?? loaded.app;
  const electronDialog = options.dialog ?? loaded.dialog;
  const electronBrowserWindow = options.BrowserWindow ?? loaded.BrowserWindow;
  const electronWebContents = options.webContents ?? loaded.webContents;

  const platform = options.platform ?? process.platform;
  const isPackaged = options.isPackaged ?? Boolean(electronApp?.isPackaged);
  const appRoot =
    options.appRoot ??
    (typeof electronApp?.getAppPath === "function" ? electronApp.getAppPath() : process.cwd());

  const metadata =
    options.metadata !== undefined
      ? options.metadata
      : readPasskeyPackageMetadata({
          platform,
          isPackaged,
          appRoot,
          ...(options.readFile !== undefined ? { readFile: options.readFile } : {}),
        });

  const warn: ((message: string, cause?: unknown) => void) | undefined =
    options.warn ??
    (options.log !== undefined
      ? (message: string, cause?: unknown) => {
          const suffix = cause instanceof Error ? `: ${cause.message}` : cause ? `: ${String(cause)}` : "";
          options.log?.(`${message}${suffix}`);
        }
      : undefined);

  const showMessageBox: PasskeyShowMessageBox<Electron.BrowserWindow> =
    electronDialog !== undefined
      ? ((
          first: Electron.BrowserWindow | PasskeyMessageBoxOptions,
          second?: PasskeyMessageBoxOptions,
        ) =>
          second !== undefined
            ? electronDialog.showMessageBox(first as Electron.BrowserWindow, second)
            : electronDialog.showMessageBox(
                first as PasskeyMessageBoxOptions,
              )) as PasskeyShowMessageBox<Electron.BrowserWindow>
      : fallbackShowMessageBox;

  const configureWebAuthn =
    typeof electronApp?.configureWebAuthn === "function"
      ? (config: ConfigureWebAuthnOptionsLike) => electronApp.configureWebAuthn?.(config)
      : undefined;

  return createPreviewPasskeys<Electron.BrowserWindow>({
    platform,
    metadata,
    ...(options.backend !== undefined ? { backend: options.backend } : {}),
    ...(options.resolveBackend !== undefined ? { resolveBackend: options.resolveBackend } : {}),
    ...(configureWebAuthn !== undefined ? { configureWebAuthn } : {}),
    showMessageBox,
    ...(electronWebContents !== undefined
      ? {
          fromFrame: (frame) => {
            try {
              return electronWebContents.fromFrame(frame as Electron.WebFrameMain);
            } catch {
              return undefined;
            }
          },
        }
      : {}),
    ...(electronBrowserWindow !== undefined
      ? {
          fromWebContents: (contents) => {
            try {
              return electronBrowserWindow.fromWebContents(contents as Electron.WebContents);
            } catch {
              return null;
            }
          },
        }
      : {}),
    ...(warn !== undefined ? { warn } : {}),
    ...(options.setTimeout !== undefined ? { setTimeout: options.setTimeout } : {}),
    ...(options.clearTimeout !== undefined ? { clearTimeout: options.clearTimeout } : {}),
  });
};
