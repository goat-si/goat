// Unit tests for built-in browser WebAuthn / Passkeys support (apps/desktop/src/preview/Passkeys.ts),
// porting GOAT v1 Passkeys.test.ts coverage to node:test with pure injectable fakes.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";

import { PASSKEY_CREATE_CHANNEL, PASSKEY_GET_CHANNEL } from "./GuestProtocol.ts";
import {
  PASSKEY_DEADLINE_MARGIN_MS,
  PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS,
  PASSKEY_NATIVE_MAX_TIMEOUT_MS,
  accountLabel,
  ceremonyDeadline,
  chooseWebAuthnAccount,
  createElectronPreviewPasskeys,
  createPreviewPasskeys,
  isTrustworthyOrigin,
  readPasskeyPackageMetadata,
  type PasskeyBackend,
  type PasskeyCeremonyContext,
  type PasskeyCeremonyResult,
  type PasskeyGuestLike,
  type PasskeyIpcInvokeEventLike,
  type PasskeyMessageBoxOptions,
  type PasskeyMessageBoxResult,
  type PasskeySessionLike,
  type PasskeyShowMessageBox,
  type PasskeyWebFrameLike,
  type PasskeyWindowLike,
  type SelectWebauthnAccountDetails,
  type WebAuthnAccountInfo,
} from "./Passkeys.ts";

type GuestHandler = (
  event: PasskeyIpcInvokeEventLike,
  publicKey: unknown,
) => Promise<PasskeyCeremonyResult>;

interface FakeFrame extends PasskeyWebFrameLike {
  origin: string;
  destroyed: boolean;
}

const makeFrame = (origin = "https://accounts.example.com"): FakeFrame => {
  const frame: FakeFrame = {
    origin,
    destroyed: false,
    isDestroyed: () => frame.destroyed,
  };
  return frame;
};

interface FakeWindow extends PasskeyWindowLike {
  destroyed: boolean;
  readonly handle: Buffer;
}

const makeWindow = (handle = Buffer.from([1, 2, 3, 4])): FakeWindow => {
  const win: FakeWindow = {
    destroyed: false,
    handle,
    isDestroyed: () => win.destroyed,
    getNativeWindowHandle: () => win.handle,
  };
  return win;
};

const makeGuest = (origin = "https://accounts.example.com") => {
  const handlers = new Map<string, GuestHandler>();
  const state = {
    focused: true,
    mainFrame: makeFrame(origin) as FakeFrame | null,
    hostWebContents: { kind: "host-web-contents" } as unknown,
  };
  const guest: PasskeyGuestLike = {
    get mainFrame() {
      return state.mainFrame;
    },
    get hostWebContents() {
      return state.hostWebContents;
    },
    isFocused: () => state.focused,
    ipc: {
      handle: (channel, handler) => {
        handlers.set(channel, handler);
      },
      removeHandler: (channel) => {
        handlers.delete(channel);
      },
    },
  };
  const invoke = async (
    channel: string,
    publicKey: unknown,
    senderFrame: PasskeyWebFrameLike | null = state.mainFrame,
  ): Promise<PasskeyCeremonyResult | undefined> => {
    const handler = handlers.get(channel);
    if (!handler) return undefined;
    return handler({ senderFrame }, publicKey);
  };
  return { guest, handlers, state, invoke };
};

const makeSession = () => {
  type Listener = (
    event: unknown,
    details: SelectWebauthnAccountDetails,
    callback: (credentialId?: string | null) => void,
  ) => void;
  const listeners: Listener[] = [];
  const session: PasskeySessionLike = {
    on: (_event, listener) => {
      listeners.push(listener);
      return session;
    },
  };
  const emitSelect = (
    accounts: ReadonlyArray<WebAuthnAccountInfo>,
    relyingPartyId = "example.com",
    frame: PasskeyWebFrameLike | null = null,
  ) => {
    let callCount = 0;
    const promise = new Promise<{
      readonly credentialId: string | null | undefined;
      readonly callCount: () => number;
    }>((resolve) => {
      const listener = listeners[0];
      assert.ok(listener, "expected a select-webauthn-account listener");
      listener({}, { relyingPartyId, accounts, frame }, (credentialId) => {
        callCount += 1;
        resolve({ credentialId, callCount: () => callCount });
      });
    });
    return promise;
  };
  return { session, listeners, emitSelect };
};

const noopShowMessageBox: PasskeyShowMessageBox = async () => ({ response: 0 });

describe("readPasskeyPackageMetadata", () => {
  it("parses valid goatWebAuthn metadata on packaged macOS builds", () => {
    const readPaths: string[] = [];
    const metadata = readPasskeyPackageMetadata({
      platform: "darwin",
      isPackaged: true,
      appRoot: "/Applications/GOAT.app/Contents/Resources/app.asar",
      joinPath: (...parts) => parts.join("/"),
      readFile: (filePath) => {
        readPaths.push(filePath);
        return JSON.stringify({
          name: "@goat2/desktop",
          goatWebAuthn: {
            touchIdKeychainAccessGroup: "ABC1234567.com.goat.desktop.webauthn",
            browserPasskeys: true,
          },
        });
      },
    });
    assert.deepEqual(readPaths, ["/Applications/GOAT.app/Contents/Resources/app.asar/package.json"]);
    assert.deepEqual(metadata, {
      touchIdKeychainAccessGroup: "ABC1234567.com.goat.desktop.webauthn",
      browserPasskeys: true,
    });
  });

  it("returns undefined on non-darwin or unpackaged builds without reading package.json", () => {
    const readFile = mock.fn(() => {
      throw new Error("should not be called");
    });
    assert.equal(
      readPasskeyPackageMetadata({
        platform: "linux",
        isPackaged: true,
        appRoot: "/app",
        readFile,
      }),
      undefined,
    );
    assert.equal(
      readPasskeyPackageMetadata({
        platform: "win32",
        isPackaged: true,
        appRoot: "/app",
        readFile,
      }),
      undefined,
    );
    assert.equal(
      readPasskeyPackageMetadata({
        platform: "darwin",
        isPackaged: false,
        appRoot: "/app",
        readFile,
      }),
      undefined,
    );
    assert.equal(readFile.mock.callCount(), 0);
  });

  it("returns undefined for missing, malformed, or invalidly typed package.json", () => {
    const cases: ReadonlyArray<() => string> = [
      () => {
        throw new Error("ENOENT");
      },
      () => "{not-json",
      () => "null",
      () => "[]",
      () => JSON.stringify({ name: "no-section" }),
      () => JSON.stringify({ goatWebAuthn: "bad" }),
      () => JSON.stringify({ goatWebAuthn: [] }),
      () => JSON.stringify({ goatWebAuthn: { touchIdKeychainAccessGroup: 42 } }),
      () => JSON.stringify({ goatWebAuthn: { browserPasskeys: "yes" } }),
    ];
    for (const readFile of cases) {
      assert.equal(
        readPasskeyPackageMetadata({
          platform: "darwin",
          isPackaged: true,
          appRoot: "/app",
          readFile,
        }),
        undefined,
      );
    }
  });
});

describe("pure helpers", () => {
  it("formats WebAuthn account labels with GOAT 1 fallback order", () => {
    assert.equal(
      accountLabel({ credentialId: "1", displayName: "Bob", name: "bob@example.com" }),
      "Bob (bob@example.com)",
    );
    assert.equal(
      accountLabel({ credentialId: "2", displayName: "Alice", name: "Alice" }),
      "Alice",
    );
    assert.equal(
      accountLabel({ credentialId: "3", name: "alice@example.com" }),
      "alice@example.com",
    );
    assert.equal(accountLabel({ credentialId: "4", displayName: "Display Only" }), "Display Only");
    assert.equal(accountLabel({ credentialId: "5" }), "Unnamed passkey");
    assert.equal(accountLabel({ credentialId: "6", name: "", displayName: "" }), "Unnamed passkey");
  });

  it("validates trustworthy origins (rejecting *.localhost, plaintext remote HTTP, file:, javascript:, null, invalid)", () => {
    assert.equal(isTrustworthyOrigin("https://example.com"), true);
    assert.equal(isTrustworthyOrigin("https://accounts.example.com:8443"), true);
    assert.equal(isTrustworthyOrigin("http://localhost:3000"), true);
    assert.equal(isTrustworthyOrigin("http://localhost"), true);
    assert.equal(isTrustworthyOrigin("http://127.0.0.1:8080"), true);
    assert.equal(isTrustworthyOrigin("http://[::1]:8080"), true);

    assert.equal(isTrustworthyOrigin("http://sub.localhost:3000"), false);
    assert.equal(isTrustworthyOrigin("http://example.com"), false);
    assert.equal(isTrustworthyOrigin("http://192.168.1.5:3000"), false);
    assert.equal(isTrustworthyOrigin("file:///tmp/a"), false);
    assert.equal(isTrustworthyOrigin("javascript:alert(1)"), false);
    assert.equal(isTrustworthyOrigin("null"), false);
    assert.equal(isTrustworthyOrigin("not a url"), false);
    assert.equal(isTrustworthyOrigin(""), false);
  });

  it("clamps ceremony deadlines with default 10m, max 60m, and +5s margin", () => {
    assert.equal(
      ceremonyDeadline(undefined),
      PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
    assert.equal(
      ceremonyDeadline(0),
      PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
    assert.equal(
      ceremonyDeadline(-100),
      PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
    assert.equal(
      ceremonyDeadline("60000"),
      PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
    assert.equal(
      ceremonyDeadline(Number.NaN),
      PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
    assert.equal(
      ceremonyDeadline(Number.POSITIVE_INFINITY),
      PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
    assert.equal(ceremonyDeadline(30_000), 30_000 + PASSKEY_DEADLINE_MARGIN_MS);
    assert.equal(
      ceremonyDeadline(PASSKEY_NATIVE_MAX_TIMEOUT_MS * 10),
      PASSKEY_NATIVE_MAX_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS,
    );
  });
});

describe("configure and status", () => {
  it("configures Touch ID WebAuthn when keychainAccessGroup and configureWebAuthn are available", () => {
    const calls: unknown[] = [];
    const controller = createPreviewPasskeys({
      platform: "darwin",
      metadata: {
        touchIdKeychainAccessGroup: "ABC1234567.com.goat.desktop.webauthn",
        browserPasskeys: false,
      },
      configureWebAuthn: (opts) => {
        calls.push(opts);
      },
      showMessageBox: noopShowMessageBox,
    });

    assert.deepEqual(controller.status(), {
      configured: false,
      bridgeEnabled: false,
      platform: "darwin",
    });
    assert.equal(controller.configure(), true);
    assert.deepEqual(calls, [{ touchID: { keychainAccessGroup: "ABC1234567.com.goat.desktop.webauthn" } }]);
    assert.deepEqual(controller.status(), {
      configured: true,
      bridgeEnabled: false,
      platform: "darwin",
    });
  });

  it("skips configuration cleanly when keychainAccessGroup or configureWebAuthn is unset", () => {
    const configureWebAuthn = mock.fn();
    const noGroup = createPreviewPasskeys({
      platform: "darwin",
      metadata: {},
      configureWebAuthn,
      showMessageBox: noopShowMessageBox,
    });
    assert.equal(noGroup.configure(), false);
    assert.equal(configureWebAuthn.mock.callCount(), 0);
    assert.equal(noGroup.status().configured, false);

    const noApi = createPreviewPasskeys({
      platform: "darwin",
      metadata: { touchIdKeychainAccessGroup: "TEAM.id.webauthn" },
      showMessageBox: noopShowMessageBox,
    });
    assert.equal(noApi.configure(), false);
    assert.equal(noApi.status().configured, false);
  });

  it("catches configureWebAuthn errors, logs a warning, and returns false without throwing", () => {
    const warnings: Array<{ message: string; cause: unknown }> = [];
    const boom = new Error("missing entitlement");
    const controller = createPreviewPasskeys({
      platform: "darwin",
      metadata: { touchIdKeychainAccessGroup: "TEAM.id.webauthn" },
      configureWebAuthn: () => {
        throw boom;
      },
      warn: (message, cause) => {
        warnings.push({ message, cause });
      },
      showMessageBox: noopShowMessageBox,
    });

    assert.equal(controller.configure(), false);
    assert.equal(controller.status().configured, false);
    assert.equal(warnings.length, 1);
    assert.match(warnings[0]?.message ?? "", /TEAM\.id\.webauthn/);
    assert.equal(warnings[0]?.cause, boom);
  });
});

describe("installSessionHandlers and select-webauthn-account", () => {
  it("is idempotent per session and never registers duplicate listeners", () => {
    const controller = createPreviewPasskeys({ showMessageBox: noopShowMessageBox });
    const { session, listeners } = makeSession();
    controller.installSessionHandlers(session);
    controller.installSessionHandlers(session);
    assert.equal(listeners.length, 1);
  });

  it("returns undefined for 0 accounts and auto-selects 1 account without showing a dialog", async () => {
    const showMessageBox = mock.fn<PasskeyShowMessageBox>(async () => ({ response: 0 }));
    const controller = createPreviewPasskeys({ showMessageBox });
    const { session, emitSelect } = makeSession();
    controller.installSessionHandlers(session);

    const none = await emitSelect([]);
    assert.equal(none.credentialId, undefined);
    assert.equal(none.callCount(), 1);
    assert.equal(showMessageBox.mock.callCount(), 0);

    const alice: WebAuthnAccountInfo = { credentialId: "cred-alice", name: "alice@example.com" };
    const single = await emitSelect([alice]);
    assert.equal(single.credentialId, "cred-alice");
    assert.equal(single.callCount(), 1);
    assert.equal(showMessageBox.mock.callCount(), 0);
  });

  it("prompts with formatted labels and parent window for 2+ accounts, handles selection and Cancel", async () => {
    const dialogCalls: Array<{ parent?: PasskeyWindowLike; options: PasskeyMessageBoxOptions }> = [];
    const responses = [1, 3];
    const showMessageBox: PasskeyShowMessageBox = async (
      first: PasskeyWindowLike | PasskeyMessageBoxOptions,
      second?: PasskeyMessageBoxOptions,
    ): Promise<PasskeyMessageBoxResult> => {
      if (second !== undefined) {
        dialogCalls.push({ parent: first as PasskeyWindowLike, options: second });
      } else {
        dialogCalls.push({ options: first as PasskeyMessageBoxOptions });
      }
      return { response: responses.shift() ?? 0 };
    };

    const parentWindow = makeWindow();
    const hostContents = { id: "host" };
    const guestFrame = makeFrame("https://example.com");
    const controller = createPreviewPasskeys({
      showMessageBox,
      fromFrame: (frame) => (frame === guestFrame ? { hostWebContents: hostContents } : undefined),
      fromWebContents: (contents) => (contents === hostContents ? parentWindow : null),
    });
    const { session, emitSelect } = makeSession();
    controller.installSessionHandlers(session);

    const accounts: ReadonlyArray<WebAuthnAccountInfo> = [
      { credentialId: "c1", name: "alice@example.com" },
      { credentialId: "c2", displayName: "Bob", name: "bob@example.com" },
      { credentialId: "c3" },
    ];

    const picked = await emitSelect(accounts, "example.com", guestFrame);
    assert.equal(picked.credentialId, "c2");
    assert.equal(picked.callCount(), 1);
    assert.equal(dialogCalls[0]?.parent, parentWindow);
    assert.deepEqual(dialogCalls[0]?.options, {
      type: "none",
      message: "Choose a passkey",
      detail: "example.com",
      buttons: ["alice@example.com", "Bob (bob@example.com)", "Unnamed passkey", "Cancel"],
      cancelId: 3,
      defaultId: 0,
      noLink: true,
    });

    const cancelled = await emitSelect(accounts, "example.com", null);
    assert.equal(cancelled.credentialId, undefined);
    assert.equal(cancelled.callCount(), 1);
    assert.equal(dialogCalls[1]?.parent, undefined);
  });

  it("invokes callback exactly once with undefined when showMessageBox rejects or throws synchronously", async () => {
    const accounts: ReadonlyArray<WebAuthnAccountInfo> = [
      { credentialId: "c1", name: "a@example.com" },
      { credentialId: "c2", name: "b@example.com" },
    ];

    const rejectingController = createPreviewPasskeys({
      showMessageBox: async () => {
        throw new Error("dialog failed");
      },
    });
    const s1 = makeSession();
    rejectingController.installSessionHandlers(s1.session);
    const rejected = await s1.emitSelect(accounts);
    assert.equal(rejected.credentialId, undefined);
    assert.equal(rejected.callCount(), 1);

    const throwingController = createPreviewPasskeys({
      showMessageBox: () => {
        throw new Error("sync dialog failure");
      },
    });
    const s2 = makeSession();
    throwingController.installSessionHandlers(s2.session);
    const thrown = await s2.emitSelect(accounts);
    assert.equal(thrown.credentialId, undefined);
    assert.equal(thrown.callCount(), 1);
  });

  it("chooseWebAuthnAccount directly supports 0, 1, and multi-account selection", async () => {
    const showMessageBox: PasskeyShowMessageBox = async () => ({ response: 0 });
    assert.equal(
      await chooseWebAuthnAccount(
        { relyingPartyId: "example.com", accounts: [], frame: null },
        { showMessageBox },
      ),
      undefined,
    );
    assert.equal(
      await chooseWebAuthnAccount(
        {
          relyingPartyId: "example.com",
          accounts: [{ credentialId: "only", displayName: "Only" }],
          frame: null,
        },
        { showMessageBox },
      ),
      "only",
    );
    assert.equal(
      await chooseWebAuthnAccount(
        {
          relyingPartyId: "example.com",
          accounts: [
            { credentialId: "first", name: "first@example.com" },
            { credentialId: "second", name: "second@example.com" },
          ],
          frame: null,
        },
        { showMessageBox },
      ),
      "first",
    );
  });
});

describe("attachGuest security invariants", () => {
  it("returns a no-op detach and installs no handlers when bridgeEnabled is false", () => {
    const controller = createPreviewPasskeys({
      metadata: { browserPasskeys: false },
      showMessageBox: noopShowMessageBox,
    });
    assert.equal(controller.bridgeEnabled, false);
    const { guest, handlers } = makeGuest();
    const detach = controller.attachGuest(guest);
    assert.equal(handlers.size, 0);
    detach();
    assert.equal(handlers.size, 0);
  });

  it("pins ceremonies to frame.origin + host nativeWindowHandle and detaches cleanly", async () => {
    const calls: Array<{
      kind: "create" | "get";
      publicKey: Readonly<Record<string, unknown>>;
      context: PasskeyCeremonyContext;
    }> = [];
    const backend: PasskeyBackend = {
      create: async (publicKey, context) => {
        calls.push({ kind: "create", publicKey, context });
        return { success: true, credential: { id: "created-1" } };
      },
      get: async (publicKey, context) => {
        calls.push({ kind: "get", publicKey, context });
        return { success: true, credential: { id: "asserted-1" } };
      },
    };
    const hostWindow = makeWindow(Buffer.from([9, 8, 7]));
    const controller = createPreviewPasskeys({
      backend,
      showMessageBox: noopShowMessageBox,
      fromWebContents: () => hostWindow,
    });
    assert.equal(controller.bridgeEnabled, true);

    const { guest, handlers, invoke } = makeGuest("https://accounts.example.com");
    const detach = controller.attachGuest(guest);
    assert.equal(handlers.size, 2);

    const createResult = await invoke(PASSKEY_CREATE_CHANNEL, {
      rp: { id: "evil.example" },
      origin: "https://spoofed.example",
    });
    assert.deepEqual(createResult, { success: true, credential: { id: "created-1" } });
    assert.equal(calls[0]?.kind, "create");
    assert.equal(calls[0]?.context.origin, "https://accounts.example.com");
    assert.deepEqual(calls[0]?.context.nativeWindowHandle, Buffer.from([9, 8, 7]));

    const getResult = await invoke(PASSKEY_GET_CHANNEL, { challenge: "abc" });
    assert.deepEqual(getResult, { success: true, credential: { id: "asserted-1" } });
    assert.equal(calls[1]?.kind, "get");
    assert.equal(calls[1]?.context.origin, "https://accounts.example.com");

    detach();
    assert.equal(handlers.size, 0);
  });

  it("rejects subframe, missing frame, unfocused guest, untrustworthy origin, destroyed host, and invalid publicKey", async () => {
    const createMock = mock.fn<PasskeyBackend["create"]>(async () => ({
      success: true,
      credential: { id: "never" },
    }));
    const getMock = mock.fn<PasskeyBackend["get"]>(async () => ({
      success: true,
      credential: { id: "never" },
    }));
    const hostWindow = makeWindow();
    const controller = createPreviewPasskeys({
      backend: { create: createMock, get: getMock },
      showMessageBox: noopShowMessageBox,
      fromWebContents: () => hostWindow,
    });

    const { guest, state, invoke } = makeGuest("https://accounts.example.com");
    controller.attachGuest(guest);
    const validPublicKey = { challenge: new Uint8Array([1]) };
    const notAllowed = { success: false, error: "NotAllowedError" };
    const typeError = { success: false, error: "TypeError" };

    // Subframe / missing frame
    const subframe = makeFrame("https://accounts.example.com");
    assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, validPublicKey, subframe), notAllowed);
    assert.deepEqual(await invoke(PASSKEY_CREATE_CHANNEL, validPublicKey, null), notAllowed);

    // Unfocused guest
    state.focused = false;
    assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, validPublicKey), notAllowed);
    state.focused = true;

    // Untrustworthy origins
    for (const badOrigin of [
      "http://sub.localhost:3000",
      "http://example.com",
      "http://192.168.1.5:3000",
      "file:///tmp/a.html",
      "javascript:alert(1)",
      "null",
    ]) {
      state.mainFrame = makeFrame(badOrigin);
      assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, validPublicKey), notAllowed);
    }
    state.mainFrame = makeFrame("https://accounts.example.com");

    // Non-object / null / array publicKey -> TypeError
    for (const badPayload of [null, undefined, "str", 123, true, [], new Date()]) {
      assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, badPayload), typeError);
      assert.deepEqual(await invoke(PASSKEY_CREATE_CHANNEL, badPayload), typeError);
    }

    // Missing or destroyed host window
    hostWindow.destroyed = true;
    assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, validPublicKey), notAllowed);
    hostWindow.destroyed = false;
    state.hostWebContents = null;
    assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, validPublicKey), notAllowed);

    assert.equal(createMock.mock.callCount(), 0);
    assert.equal(getMock.mock.callCount(), 0);
  });

  it("rejects concurrent ceremonies and discards credentials if frame navigates, changes origin, or is destroyed during ceremony", async () => {
    let resolveCeremony: (result: PasskeyCeremonyResult) => void = () => {};
    let started: () => void = () => {};
    let startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });
    const backend: PasskeyBackend = {
      create: async () => ({ success: false, error: "NotAllowedError" }),
      get: () => {
        started();
        return new Promise<PasskeyCeremonyResult>((resolve) => {
          resolveCeremony = resolve;
        });
      },
    };
    const controller = createPreviewPasskeys({
      backend,
      showMessageBox: noopShowMessageBox,
      fromWebContents: () => makeWindow(),
    });
    const { guest, state, invoke } = makeGuest("https://accounts.example.com");
    controller.attachGuest(guest);

    const notAllowed = { success: false, error: "NotAllowedError" };

    // 1. Concurrent ceremony rejected while in flight; origin change discards result
    const first = invoke(PASSKEY_GET_CHANNEL, { challenge: "1" });
    await startedPromise;
    assert.deepEqual(await invoke(PASSKEY_GET_CHANNEL, { challenge: "2" }), notAllowed);

    assert.ok(state.mainFrame);
    state.mainFrame.origin = "https://other.example";
    resolveCeremony({ success: true, credential: { id: "stale-origin" } });
    assert.deepEqual(await first, notAllowed);

    // 2. Main frame replaced during ceremony -> discarded
    state.mainFrame = makeFrame("https://accounts.example.com");
    startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });
    const second = invoke(PASSKEY_GET_CHANNEL, { challenge: "3" });
    await startedPromise;
    state.mainFrame = makeFrame("https://accounts.example.com");
    resolveCeremony({ success: true, credential: { id: "stale-frame" } });
    assert.deepEqual(await second, notAllowed);

    // 3. Frame destroyed during ceremony -> discarded
    startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });
    const third = invoke(PASSKEY_GET_CHANNEL, { challenge: "4" });
    await startedPromise;
    state.mainFrame.destroyed = true;
    resolveCeremony({ success: true, credential: { id: "destroyed-frame" } });
    assert.deepEqual(await third, notAllowed);
  });

  it("enforces ceremony deadline timeout and clears timers on both settlement and timeout", async () => {
    const scheduled: Array<{ id: number; delayMs: number; callback: () => void }> = [];
    const cleared: number[] = [];
    let nextId = 1;

    let resolveGet: ((result: PasskeyCeremonyResult) => void) | undefined;
    const backend: PasskeyBackend = {
      create: async () => ({ success: true, credential: { id: "fast" } }),
      get: () =>
        new Promise<PasskeyCeremonyResult>((resolve) => {
          resolveGet = resolve;
        }),
    };
    const controller = createPreviewPasskeys({
      backend,
      showMessageBox: noopShowMessageBox,
      fromWebContents: () => makeWindow(),
      setTimeout: (callback, delayMs) => {
        const id = nextId++;
        scheduled.push({ id, delayMs, callback });
        return id;
      },
      clearTimeout: (handle) => {
        cleared.push(handle as number);
      },
    });

    const { guest, invoke } = makeGuest("https://accounts.example.com");
    controller.attachGuest(guest);

    // Fast settlement clears timer immediately
    const fast = await invoke(PASSKEY_CREATE_CHANNEL, { timeout: 12_000 });
    assert.deepEqual(fast, { success: true, credential: { id: "fast" } });
    assert.equal(scheduled[0]?.delayMs, 12_000 + PASSKEY_DEADLINE_MARGIN_MS);
    assert.deepEqual(cleared, [1]);

    // Unsettled ceremony hits deadline timeout and releases lock
    const slowPromise = invoke(PASSKEY_GET_CHANNEL, { timeout: 30_000 });
    await Promise.resolve();
    assert.equal(scheduled.length, 2);
    assert.equal(scheduled[1]?.delayMs, 30_000 + PASSKEY_DEADLINE_MARGIN_MS);
    scheduled[1]?.callback();

    assert.deepEqual(await slowPromise, { success: false, error: "NotAllowedError" });
    assert.deepEqual(cleared, [1, 2]);

    // Lock was released after timeout so a subsequent ceremony succeeds
    const afterTimeout = await invoke(PASSKEY_CREATE_CHANNEL, {});
    assert.deepEqual(afterTimeout, { success: true, credential: { id: "fast" } });
    assert.equal(scheduled[2]?.delayMs, PASSKEY_NATIVE_DEFAULT_TIMEOUT_MS + PASSKEY_DEADLINE_MARGIN_MS);
    assert.deepEqual(cleared, [1, 2, 3]);
    resolveGet?.({ success: true, credential: { id: "too-late" } });
  });
});

describe("createElectronPreviewPasskeys", () => {
  it("wires injected Electron app/dialog/BrowserWindow/webContents and package.json gating", () => {
    const configureCalls: unknown[] = [];
    const controller = createElectronPreviewPasskeys({
      platform: "darwin",
      isPackaged: true,
      appRoot: "/Applications/GOAT.app/Contents/Resources/app.asar",
      readFile: () =>
        JSON.stringify({
          goatWebAuthn: {
            touchIdKeychainAccessGroup: "TEAM999.com.goat.desktop.webauthn",
            browserPasskeys: true,
          },
        }),
      app: {
        isPackaged: true,
        getAppPath: () => "/Applications/GOAT.app/Contents/Resources/app.asar",
        configureWebAuthn: (opts) => {
          configureCalls.push(opts);
        },
      },
      dialog: { showMessageBox: async () => ({ response: 0 }) },
      BrowserWindow: { fromWebContents: () => null },
      webContents: { fromFrame: () => undefined },
    });

    assert.equal(controller.bridgeEnabled, false);
    assert.equal(controller.configure(), true);
    assert.deepEqual(configureCalls, [{ touchID: { keychainAccessGroup: "TEAM999.com.goat.desktop.webauthn" } }]);
    assert.deepEqual(controller.status(), {
      configured: true,
      bridgeEnabled: false,
      platform: "darwin",
    });
  });

  it("supports explicit metadata/backend overrides and log forwarding", () => {
    const logLines: string[] = [];
    const backend: PasskeyBackend = {
      create: async () => ({ success: true, credential: { id: "c" } }),
      get: async () => ({ success: true, credential: { id: "g" } }),
    };
    const controller = createElectronPreviewPasskeys({
      platform: "darwin",
      isPackaged: false,
      metadata: { touchIdKeychainAccessGroup: "TEAM.id.webauthn", browserPasskeys: true },
      backend,
      app: {
        configureWebAuthn: () => {
          throw new Error("denied");
        },
      },
      dialog: { showMessageBox: async () => ({ response: 0 }) },
      BrowserWindow: { fromWebContents: () => null },
      webContents: { fromFrame: () => undefined },
      log: (line) => logLines.push(line),
    });

    assert.equal(controller.bridgeEnabled, true);
    assert.equal(controller.configure(), false);
    assert.equal(logLines.length, 1);
    assert.match(logLines[0] ?? "", /TEAM\.id\.webauthn.*denied/);
  });
});
