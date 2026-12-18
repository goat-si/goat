import CryptoKit
import Foundation
import LocalAuthentication
import Security

/// A refusal of an approval signing call: the JS error code (ERR_*) and a message without key material.
public struct ApprovalSigningError: Error {
  public let code: String
  public let message: String
}

/// The QR approval signing key: an Ed25519 seed in the Keychain behind the current biometry set (in memory on the
/// Simulator). Moved unchanged from the Go-linked GoatPen module (mobile Pen L3-A) with the same Keychain services and
/// account, so a key an earlier build provisioned keeps signing without a new provisioning.
public final class ApprovalSigningKeys: @unchecked Sendable {
  public static let shared = ApprovalSigningKeys()

  static let keyService = "si.goat.mobile.approvalSignKey.v1"
  static let pubService = "si.goat.mobile.approvalSignPub.v1"
  static let account = "default"

  private let lock = NSLock()
  private var simulatorSeed: Data?

  static func zeroData(_ data: inout Data) {
    let count = data.count
    guard count > 0 else { return }
    data.withUnsafeMutableBytes { buf in
      if let base = buf.baseAddress {
        _ = memset_s(base, count, 0, count)
      }
    }
  }

  static func decodeKey(_ value: String) throws -> Data {
    let base = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
    guard let data = Data(base64Encoded: base + String(repeating: "=", count: (4 - base.count % 4) % 4)) else {
      throw ApprovalSigningError(code: "ERR_INVALID_TRANSCRIPT", message: "Invalid base64url transcript")
    }
    return data
  }

  static func encodeKey(_ value: Data) -> String {
    value.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
      .replacingOccurrences(of: "=", with: "")
  }

  private func isBiometryAvailable() -> Bool {
    let context = LAContext()
    var error: NSError?
    return context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
  }

  public func reset() {
#if targetEnvironment(simulator)
    lock.lock()
    if var existing = simulatorSeed {
      Self.zeroData(&existing)
      simulatorSeed = nil
    }
    lock.unlock()
#endif
    for service in [Self.keyService, Self.pubService] {
      let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: Self.account,
      ]
      SecItemDelete(query as CFDictionary)
    }
  }

  private func readNonSecretSignPub() -> String? {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.pubService,
      kSecAttrAccount as String: Self.account,
      kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    guard status == errSecSuccess, let data = item as? Data, data.count == 32 else { return nil }
    return Self.encodeKey(data)
  }

  private func hasPrivateKeyInKeychain() -> Bool {
    let checkCtx = LAContext()
    checkCtx.interactionNotAllowed = true
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.keyService,
      kSecAttrAccount as String: Self.account,
      kSecUseAuthenticationContext as String: checkCtx,
      kSecReturnAttributes as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    return status == errSecSuccess || status == errSecInteractionNotAllowed
  }

  public func status() -> [String: Any] {
#if targetEnvironment(simulator)
    lock.lock()
    let seedCopy = simulatorSeed
    lock.unlock()
    if var seed = seedCopy {
      defer { Self.zeroData(&seed) }
      if let priv = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed) {
        return [
          "provisioned": true,
          "signPub": Self.encodeKey(priv.publicKey.rawRepresentation),
          "biometricAvailable": true,
          "biometricProtection": "simulator_memory",
        ]
      }
    }
    return ["provisioned": false, "biometricAvailable": true, "biometricProtection": "simulator_memory"]
#else
    let biometricAvailable = isBiometryAvailable()
    let hasPrivate = hasPrivateKeyInKeychain()
    let signPub = hasPrivate ? readNonSecretSignPub() : nil
    var out: [String: Any] = [
      "provisioned": hasPrivate && signPub != nil,
      "biometricAvailable": biometricAvailable,
      "biometricProtection": biometricAvailable ? "ios_keychain_biometry" : "unavailable",
    ]
    if let signPub, hasPrivate { out["signPub"] = signPub }
    return out
#endif
  }

  public func provision() throws -> [String: Any] {
    let priv = Curve25519.Signing.PrivateKey()
    let pubData = priv.publicKey.rawRepresentation
    let pubB64 = Self.encodeKey(pubData)
#if targetEnvironment(simulator)
    var rawSeed = priv.rawRepresentation
    lock.lock()
    if var prev = simulatorSeed { Self.zeroData(&prev) }
    simulatorSeed = rawSeed
    lock.unlock()
    Self.zeroData(&rawSeed)
    return ["signPub": pubB64, "biometricProtection": "simulator_memory"]
#else
    guard isBiometryAvailable() else {
      throw ApprovalSigningError(
        code: "ERR_BIOMETRIC_UNAVAILABLE", message: "Face ID or Touch ID is required and must be enrolled on this device.")
    }
    var cfError: Unmanaged<CFError>?
    guard let accessControl = SecAccessControlCreateWithFlags(
      kCFAllocatorDefault, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .biometryCurrentSet, &cfError
    ) else {
      let msg = cfError?.takeRetainedValue().localizedDescription ?? "Unable to create biometric access control"
      throw ApprovalSigningError(code: "ERR_BIOMETRIC_UNAVAILABLE", message: msg)
    }
    reset()
    var rawSeed = priv.rawRepresentation
    defer { Self.zeroData(&rawSeed) }
    let keyAttrs: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.keyService,
      kSecAttrAccount as String: Self.account,
      kSecValueData as String: rawSeed,
      kSecAttrAccessControl as String: accessControl,
    ]
    let addKeyStatus = SecItemAdd(keyAttrs as CFDictionary, nil)
    guard addKeyStatus == errSecSuccess else {
      throw ApprovalSigningError(code: "ERR_KEYCHAIN_SAVE", message: "Failed to store approval signing key (OSStatus \(addKeyStatus))")
    }
    let pubAttrs: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.pubService,
      kSecAttrAccount as String: Self.account,
      kSecValueData as String: pubData,
      kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
    ]
    let addPubStatus = SecItemAdd(pubAttrs as CFDictionary, nil)
    guard addPubStatus == errSecSuccess else {
      reset()
      throw ApprovalSigningError(code: "ERR_KEYCHAIN_SAVE", message: "Failed to store approval public key (OSStatus \(addPubStatus))")
    }
    return ["signPub": pubB64, "biometricProtection": "ios_keychain_biometry"]
#endif
  }

  /// Asks for biometry, unlocks the seed and signs. \`completion\` runs once, on \`queue\` after the prompt.
  public func sign(
    transcript: Data,
    reason: String,
    queue: DispatchQueue,
    completion: @escaping @Sendable (Result<[String: Any], ApprovalSigningError>) -> Void
  ) {
#if targetEnvironment(simulator)
    lock.lock()
    let seedCopy = simulatorSeed
    lock.unlock()
    guard var seed = seedCopy else {
      completion(.failure(ApprovalSigningError(code: "ERR_KEY_NOT_PROVISIONED", message: "Approval signing key has not been provisioned")))
      return
    }
    defer { Self.zeroData(&seed) }
    do {
      let priv = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
      let sig = try priv.signature(for: transcript)
      completion(.success([
        "signature": Self.encodeKey(sig),
        "signPub": Self.encodeKey(priv.publicKey.rawRepresentation),
        "biometricProtection": "simulator_memory",
      ]))
    } catch {
      completion(.failure(ApprovalSigningError(code: "ERR_SIGN_FAILED", message: error.localizedDescription)))
    }
#else
    let context = LAContext()
    context.localizedFallbackTitle = ""
    var canEvalError: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &canEvalError) else {
      completion(.failure(ApprovalSigningError(
        code: "ERR_BIOMETRIC_UNAVAILABLE", message: canEvalError?.localizedDescription ?? "Biometric authentication is unavailable")))
      return
    }
    let trimmedReason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
    let promptReason = trimmedReason.isEmpty ? "Confirm GOAT 2 approval" : trimmedReason
    context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: promptReason) { success, authError in
      queue.async {
        if !success {
          let nsErr = authError as NSError?
          let laCode = nsErr.flatMap { LAError.Code(rawValue: $0.code) }
          let code: String
          switch laCode {
          case .userCancel, .appCancel, .systemCancel:
            code = "ERR_BIOMETRIC_CANCELLED"
          case .biometryNotAvailable, .biometryNotEnrolled, .biometryLockout, .passcodeNotSet:
            code = "ERR_BIOMETRIC_UNAVAILABLE"
          default:
            code = "ERR_BIOMETRIC_FAILED"
          }
          completion(.failure(ApprovalSigningError(code: code, message: nsErr?.localizedDescription ?? "Biometric authentication did not succeed")))
          return
        }
        let query: [String: Any] = [
          kSecClass as String: kSecClassGenericPassword,
          kSecAttrService as String: Self.keyService,
          kSecAttrAccount as String: Self.account,
          kSecUseAuthenticationContext as String: context,
          kSecReturnData as String: true,
          kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound {
          completion(.failure(ApprovalSigningError(code: "ERR_KEY_NOT_PROVISIONED", message: "Approval signing key has not been provisioned")))
          return
        }
        guard status == errSecSuccess, var seed = item as? Data, seed.count == 32 else {
          completion(.failure(ApprovalSigningError(code: "ERR_KEYCHAIN_READ", message: "Could not unlock approval signing key (OSStatus \(status))")))
          return
        }
        defer { Self.zeroData(&seed) }
        do {
          let priv = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
          let sig = try priv.signature(for: transcript)
          completion(.success([
            "signature": Self.encodeKey(sig),
            "signPub": Self.encodeKey(priv.publicKey.rawRepresentation),
            "biometricProtection": "ios_keychain_biometry",
          ]))
        } catch {
          completion(.failure(ApprovalSigningError(code: "ERR_SIGN_FAILED", message: error.localizedDescription)))
        }
      }
    }
#endif
  }
}
