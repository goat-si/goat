import Foundation
import Security
#if canImport(UIKit)
import UIKit
#endif

/// Keychain accessibility classification matching `apps/mobile` (`expo-secure-store@58.0.2`).
public enum LegacySecureStoreAccessibility: Equatable, Sendable {
  /// Default `expo-secure-store` accessibility (`kSecAttrAccessibleWhenUnlocked`).
  case whenUnlocked
  /// Device-only accessibility (`kSecAttrAccessibleWhenUnlockedThisDeviceOnly`), required for
  /// `goat.mobile.display.key.v1` and `goat.voice.environment-grant.v1`.
  case whenUnlockedThisDeviceOnly

  public var secAttrValue: CFString {
    switch self {
    case .whenUnlocked:
      return kSecAttrAccessibleWhenUnlocked
    case .whenUnlockedThisDeviceOnly:
      return kSecAttrAccessibleWhenUnlockedThisDeviceOnly
    }
  }
}

public enum LegacySecureStoreError: Error, Equatable, Sendable {
  /// Device is locked and Keychain item is `WhenUnlocked` (`errSecInteractionNotAllowed`).
  case protectedDataUnavailable
  /// Keychain item exists, but its bytes are not valid UTF-8.
  case invalidUTF8
  /// Unexpected Keychain OSStatus failure.
  case keychainStatus(OSStatus)
}

/// Low-level Keychain query abstraction so `LegacyExpoSecureStoreReader` can be verified in unit
/// tests without touching the host's login Keychain.
public protocol LegacySecureStoreKeychainClient: Sendable {
  func copyMatching(_ query: [String: Any]) -> (status: OSStatus, result: AnyObject?)
  func delete(_ query: [String: Any]) -> OSStatus
}

public struct SecurityFrameworkKeychainClient: LegacySecureStoreKeychainClient {
  public init() {}

  public func copyMatching(_ query: [String: Any]) -> (status: OSStatus, result: AnyObject?) {
    var result: AnyObject?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    return (status, result)
  }

  public func delete(_ query: [String: Any]) -> OSStatus {
    SecItemDelete(query as CFDictionary)
  }
}

/// Reads and cleans up Keychain items originally written by `expo-secure-store@58.0.2`
/// (`apps/mobile/src/persistence/namespaced-secure-store.ts`), preserving zero-re-pair cutover
/// under `U9ATA49N28.si.goat.goat2.mobile` (M0-A RFC Section 1.2 Trap 1).
public final class LegacyExpoSecureStoreReader: @unchecked Sendable {
  /// Default `expo-secure-store@58.0.2` service search order for unauthenticated keys.
  public static let defaultServices: [String] = ["app:no-auth", "app"]
  /// Extended service search order when a key may have been stored with `requireAuthentication`.
  public static let authenticatedServices: [String] = ["app:auth", "app:no-auth", "app"]
  /// Keys explicitly persisted with `WHEN_UNLOCKED_THIS_DEVICE_ONLY` by `apps/mobile`.
  public static let deviceOnlyKeys: Set<String> = [
    "goat.mobile.display.key.v1",
    "goat.voice.environment-grant.v1",
  ]

  public let accessGroup: String?
  public let services: [String]
  private let client: any LegacySecureStoreKeychainClient

  public init(
    accessGroup: String? = nil,
    services: [String] = LegacyExpoSecureStoreReader.defaultServices,
    client: any LegacySecureStoreKeychainClient = SecurityFrameworkKeychainClient()
  ) {
    self.accessGroup = accessGroup
    self.services = services
    self.client = client
  }

  /// Expected Keychain accessibility for `key` during cutover migration.
  public static func expectedAccessibility(for key: String) -> LegacySecureStoreAccessibility {
    deviceOnlyKeys.contains(key) ? .whenUnlockedThisDeviceOnly : .whenUnlocked
  }

  /// Reads the UTF-8 string value stored for `key`, probing `services` in exact order (`["app:no-auth", "app"]`).
  /// Probes `kSecAttrAccount` + `kSecAttrGeneric` first (matching `expo-secure-store@58.0.2`),
  /// then falls back to `kSecAttrAccount`-only for older entries that omitted `kSecAttrGeneric`.
  public func readString(forKey key: String) throws -> String? {
    guard let data = try readData(forKey: key) else { return nil }
    guard let text = String(data: data, encoding: .utf8) else {
      throw LegacySecureStoreError.invalidUTF8
    }
    return text
  }

  /// Reads the raw bytes stored for `key` across the configured legacy `expo-secure-store` services.
  public func readData(forKey key: String) throws -> Data? {
    guard !key.isEmpty else { return nil }
    let keyData = Data(key.utf8)

    for service in services {
      for includeGeneric in [true, false] {
        var query = baseQuery(service: service, key: key, keyData: keyData, includeGeneric: includeGeneric)
        query[kSecReturnData as String] = kCFBooleanTrue
        query[kSecMatchLimit as String] = kSecMatchLimitOne

        let (status, result) = client.copyMatching(query)
        switch status {
        case errSecSuccess:
          if let data = result as? Data {
            return data
          }
          return nil
        case errSecItemNotFound:
          continue
        case errSecInteractionNotAllowed:
          throw LegacySecureStoreError.protectedDataUnavailable
        default:
          throw LegacySecureStoreError.keychainStatus(status)
        }
      }
    }
    return nil
  }

  /// Deletes every legacy slot for `key` across `services` (used when rotating or revoking a secret
  /// so revoked credentials can never linger in legacy Keychain slots).
  @discardableResult
  public func delete(forKey key: String) throws -> Bool {
    guard !key.isEmpty else { return false }
    let keyData = Data(key.utf8)
    var deletedAny = false

    for service in services {
      for includeGeneric in [true, false] {
        let query = baseQuery(service: service, key: key, keyData: keyData, includeGeneric: includeGeneric)
        let status = client.delete(query)
        switch status {
        case errSecSuccess:
          deletedAny = true
        case errSecItemNotFound:
          continue
        case errSecInteractionNotAllowed:
          throw LegacySecureStoreError.protectedDataUnavailable
        default:
          throw LegacySecureStoreError.keychainStatus(status)
        }
      }
    }
    return deletedAny
  }

  private func baseQuery(
    service: String,
    key: String,
    keyData: Data,
    includeGeneric: Bool
  ) -> [String: Any] {
    var query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: key,
    ]
    if includeGeneric {
      query[kSecAttrGeneric as String] = keyData
    }
    if let accessGroup, !accessGroup.isEmpty {
      query[kSecAttrAccessGroup as String] = accessGroup
    }
    return query
  }
}

/// Gates startup Keychain reads until iOS protected data is available (`WhenUnlocked` items fail
/// with `errSecInteractionNotAllowed` during a locked background launch such as silent push).
/// Mirrors `apps/mobile/src/lib/protectedData.ts:10-36`.
public final class ProtectedDataGate: @unchecked Sendable {
  private let lock = NSLock()
  private let isAvailableProvider: @Sendable () -> Bool
  private let deliveryQueue: DispatchQueue
  private var waiters: [@Sendable () -> Void] = []
  private var observing = false
  #if canImport(UIKit)
  private var observers: [NSObjectProtocol] = []
  #endif

  public init(
    isAvailable: @escaping @Sendable () -> Bool,
    deliveryQueue: DispatchQueue = .main
  ) {
    self.isAvailableProvider = isAvailable
    self.deliveryQueue = deliveryQueue
  }

  deinit {
    stopObserving()
  }

  public var isProtectedDataAvailable: Bool {
    isAvailableProvider()
  }

  /// Invokes `action` immediately when protected data is already available; otherwise queues it
  /// until `notifyProtectedDataAvailable()` fires (driven by UIKit notifications in the app).
  public func whenProtectedDataAvailable(_ action: @escaping @Sendable () -> Void) {
    if isAvailableProvider() {
      action()
      return
    }
    lock.lock()
    if isAvailableProvider() {
      lock.unlock()
      action()
      return
    }
    waiters.append(action)
    lock.unlock()
  }

  /// Flushes all pending waiters if protected data is now available.
  public func notifyProtectedDataAvailable() {
    guard isAvailableProvider() else { return }
    lock.lock()
    let pending = waiters
    waiters.removeAll()
    lock.unlock()
    guard !pending.isEmpty else { return }
    deliveryQueue.async {
      for waiter in pending {
        waiter()
      }
    }
  }

  public func stopObserving() {
    #if canImport(UIKit)
    lock.lock()
    let existing = observers
    observers.removeAll()
    observing = false
    lock.unlock()
    for observer in existing {
      NotificationCenter.default.removeObserver(observer)
    }
    #else
    lock.lock()
    observing = false
    lock.unlock()
    #endif
  }
}

#if canImport(UIKit)
private final class ProtectedDataAvailabilityState: @unchecked Sendable {
  private let lock = NSLock()
  private var available: Bool

  init(initial: Bool) {
    self.available = initial
  }

  func get() -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return available
  }

  func set(_ value: Bool) {
    lock.lock()
    available = value
    lock.unlock()
  }
}

public extension ProtectedDataGate {
  /// App-wide gate backed by `UIApplication.shared.isProtectedDataAvailable` without ever
  /// blocking a background thread with `DispatchQueue.main.sync`.
  @MainActor
  static func makeApplicationGate(
    application: UIApplication? = nil,
    notificationCenter: NotificationCenter = .default
  ) -> ProtectedDataGate {
    let app = application ?? UIApplication.shared
    let state = ProtectedDataAvailabilityState(initial: app.isProtectedDataAvailable)
    let gate = ProtectedDataGate(
      isAvailable: { state.get() },
      deliveryQueue: .main
    )
    gate.startObservingUIKit(
      application: app,
      state: state,
      notificationCenter: notificationCenter
    )
    return gate
  }

  @MainActor
  private func startObservingUIKit(
    application: UIApplication,
    state: ProtectedDataAvailabilityState,
    notificationCenter: NotificationCenter
  ) {
    lock.lock()
    if observing {
      lock.unlock()
      return
    }
    observing = true
    lock.unlock()

    let didBecomeAvailable = notificationCenter.addObserver(
      forName: UIApplication.protectedDataDidBecomeAvailableNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      state.set(true)
      self?.notifyProtectedDataAvailable()
    }
    let willBecomeUnavailable = notificationCenter.addObserver(
      forName: UIApplication.protectedDataWillBecomeUnavailableNotification,
      object: nil,
      queue: .main
    ) { _ in
      state.set(false)
    }
    let didBecomeActive = notificationCenter.addObserver(
      forName: UIApplication.didBecomeActiveNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      let current = MainActor.assumeIsolated { application.isProtectedDataAvailable }
      state.set(current)
      if current {
        self?.notifyProtectedDataAvailable()
      }
    }

    let registered = [didBecomeAvailable, willBecomeUnavailable, didBecomeActive]
    lock.lock()
    if observing {
      observers = registered
      lock.unlock()
    } else {
      lock.unlock()
      for observer in registered {
        notificationCenter.removeObserver(observer)
      }
    }
    state.set(application.isProtectedDataAvailable)
    notifyProtectedDataAvailable()
  }
}
#endif
