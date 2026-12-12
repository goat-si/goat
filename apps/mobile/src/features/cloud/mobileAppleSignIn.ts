import { requireOptionalNativeModule } from "expo";
import * as apple from "expo-apple-authentication";
import { loadCrypto } from "../../native/lazyNativeModules";
import { sanitizeLoginBaseUrl, type MobileDeviceTokenPayload } from "./mobileOAuth";

export async function signInWithApple(options: { readonly noiseKey: string; readonly deviceName: string }): Promise<MobileDeviceTokenPayload> {
  const native = requireOptionalNativeModule<{
    exchange(options: Readonly<Record<string, string>>): Promise<string>;
  }>("GoatPenAppleSignIn");
  if (!native) throw new Error("Apple sign-in is unavailable.");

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
  const raw = await native.exchange({
    ...options,
    loginUrl: sanitizeLoginBaseUrl(undefined),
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
