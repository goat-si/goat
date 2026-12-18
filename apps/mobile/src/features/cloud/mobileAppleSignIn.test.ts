import { beforeEach, expect, it, vi } from "vite-plus/test";
import { penServicesLaunch } from "../../lib/penServicesSwitch";
import { signInWithApple } from "./mobileAppleSignIn";

const mocks = vi.hoisted(() => ({
  nativeExchange: vi.fn(),
  signIn: vi.fn(),
  getRandomBytes: vi.fn(),
}));

vi.mock("expo-apple-authentication", () => ({
  AppleAuthenticationScope: { EMAIL: 1 },
  signInAsync: mocks.signIn,
}));
// The Apple exchange runs on the pairing group's Rust service (GoatPenRs.Pairing.signInWithApple; Rust only since L3-A).
const pairing = vi.hoisted(() => ({
  version: () => 1,
  signInWithApple: (options: Record<string, string>) => mocks.nativeExchange(options),
}));
vi.mock("../../native/lazyNativeModules", () => ({
  loadCrypto: async () => ({ getRandomBytes: mocks.getRandomBytes }),
  loadExpo: async () => ({
    requireOptionalNativeModule: (name: string) => (name === "GoatPenRs" ? { Pairing: pairing } : null),
  }),
}));

penServicesLaunch({ native: () => ({ Pairing: pairing }), isForeground: () => true });

beforeEach(() => {
  mocks.nativeExchange.mockReset();
  mocks.signIn.mockReset();
  mocks.getRandomBytes.mockReset()
    .mockImplementationOnce((size: number) => new Uint8Array(size).fill(1))
    .mockImplementationOnce((size: number) => new Uint8Array(size).fill(2));
});

it("passes the Apple nonce to native exchange and returns a verified account payload", async () => {
  const nonce = "02".repeat(32);
  mocks.signIn.mockImplementationOnce(async (options: { state: string; nonce: string }) => {
    expect(options.state === options.nonce).toBe(false);
    expect(options.nonce === nonce).toBe(true);
    return { state: options.state, identityToken: "fixture", authorizationCode: null };
  });
  mocks.nativeExchange.mockResolvedValueOnce(JSON.stringify({
    accountId: "acct_fixture", provider: "apple", assertionJson: "{}", members: null,
  }));
  const result = await signInWithApple({ noiseKey: "fixture", deviceName: "iPhone", loginUrl: "https://auth.example.test" });
  expect(mocks.nativeExchange.mock.calls[0]?.[0].nonce === nonce).toBe(true);
  expect(result).toMatchObject({ accountId: "acct_fixture", provider: "apple", members: [] });
});

it("refuses an Apple result without a matching state before native exchange", async () => {
  mocks.signIn.mockResolvedValueOnce({ state: "mismatch", identityToken: "fixture" });
  await expect(signInWithApple({ noiseKey: "fixture", deviceName: "iPhone", loginUrl: "https://auth.example.test" }))
    .rejects.toThrow("Apple sign-in could not be verified.");
  expect(mocks.nativeExchange).not.toHaveBeenCalled();
});
