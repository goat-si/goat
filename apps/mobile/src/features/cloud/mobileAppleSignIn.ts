import * as apple from "expo-apple-authentication";
import { penPairingServices } from "../../connection/penPairingServices";
import { loadCrypto } from "../../native/lazyNativeModules";
import type { MobileDeviceTokenPayload } from "./mobileOAuth";

export async function signInWithApple(options: {
  readonly noiseKey: string;
  readonly deviceName: string;
  readonly loginUrl: string;
}): Promise<MobileDeviceTokenPayload> {
  // GoatPenRs.Pairing (Rust only since mobile Pen L3-A); a build without it reports Apple sign-in unavailable.
  const services = penPairingServices();
  if (!(await services.appleSignInAvailable())) throw new Error("Apple sign-in is unavailable.");

  const crypto = await loadCrypto();
  const randomHex = () => Array.from(crypto.getRandomBytes(32), (byte) => byte.toString(16).padStart(2, "0")).join("");
  const state = randomHex();
  const nonce = randomHex();
  const credential = await apple.signInAsync({
    state,
    nonce,
    requestedScopes: [apple.AppleAuthenticationScope.EMAIL],
  });
  if (credential.state !== state || !credential.identityToken) {
    throw new Error("Apple sign-in could not be verified.");
  }
  const raw = await services.exchangeAppleSignIn({
    ...options,
    identityToken: credential.identityToken,
    authorizationCode: credential.authorizationCode ?? "",
    nonce,
  });
  const result = JSON.parse(raw) as Partial<MobileDeviceTokenPayload> | null;
  if (result?.provider !== "apple" || !result.accountId || !result.assertionJson) {
    throw new Error("Apple sign-in could not be verified.");
  }
  return {
    accountId: result.accountId,
    sub: result.sub ?? result.accountId,
    email: result.email ?? "",
    provider: "apple",
    assertionJson: result.assertionJson,
    ...(result.entitlement ? { entitlement: result.entitlement } : {}),
    ...(result.meshId ? { meshId: result.meshId } : {}),
    members: result.members ?? [],
  };
}
