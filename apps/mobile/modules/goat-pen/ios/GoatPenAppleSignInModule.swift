import ExpoModulesCore
import Foundation
import GoatPen

public final class GoatPenAppleSignInModule: Module {
  public func definition() -> ModuleDefinition {
    Name("GoatPenAppleSignIn")

    AsyncFunction("exchange") { (options: [String: String], promise: Promise) in
      guard let noiseKey = options["noiseKey"], let loginURL = options["loginUrl"],
            let deviceName = options["deviceName"], let identityToken = options["identityToken"],
            let nonce = options["nonce"] else {
        promise.reject("ERR_PEN_APPLE_SIGN_IN", "Apple sign-in could not be completed.")
        return
      }
      var error: NSError?
      let result = PenbridgeSignInWithApple(
        noiseKey, loginURL, deviceName, identityToken, options["authorizationCode"] ?? "", nonce, 15000, &error
      )
      if error != nil {
        promise.reject("ERR_PEN_APPLE_SIGN_IN", "Apple sign-in could not be completed.")
        return
      }
      promise.resolve(result)
    }.runOnQueue(DispatchQueue.global(qos: .userInitiated))
  }
}
