import Foundation

/// Persistence contract for the strict opt-in crash export preference (OFF by default).
public protocol CrashOptInStore: Sendable {
    func isOptedIn() -> Bool
    func setOptIn(_ enabled: Bool)
}

/// Pure in-memory `CrashOptInStore` defaulting strictly to `optIn = false`.
public final class InMemoryCrashOptInStore: CrashOptInStore, @unchecked Sendable {
    private let lock = NSLock()
    private var optedIn: Bool

    public init(initialOptIn: Bool = false) {
        self.optedIn = initialOptIn
    }

    public func isOptedIn() -> Bool {
        lock.withLock { optedIn }
    }

    public func setOptIn(_ enabled: Bool) {
        lock.withLock { optedIn = enabled }
    }
}

/// Lazy `UserDefaults`-backed `CrashOptInStore` defaulting strictly to `false`.
///
/// Resolves `UserDefaults` lazily on first access so constructing this store during app launch
/// performs zero main-thread disk I/O.
public final class UserDefaultsCrashOptInStore: CrashOptInStore, @unchecked Sendable {
    public static let defaultOptInKey = "si.goat.mobile.crash_capture.opt_in"

    private let lock = NSLock()
    private let suiteName: String?
    private let key: String
    private var injectedDefaults: UserDefaults?

    /// Creates a lazy store targeting `UserDefaults.standard` (or an isolated `suiteName`)
    /// with zero disk I/O at initialization time.
    public init(
        suiteName: String? = nil,
        key: String = defaultOptInKey
    ) {
        self.suiteName = suiteName
        self.key = key
        self.injectedDefaults = nil
    }

    /// Creates a store backed by an explicitly provided `UserDefaults` instance (e.g. unit tests).
    public init(
        userDefaults: UserDefaults,
        key: String = defaultOptInKey
    ) {
        self.suiteName = nil
        self.key = key
        self.injectedDefaults = userDefaults
    }

    public func isOptedIn() -> Bool {
        guard let defaults = resolveDefaults() else { return false }
        return defaults.bool(forKey: key)
    }

    public func setOptIn(_ enabled: Bool) {
        guard let defaults = resolveDefaults() else { return }
        defaults.set(enabled, forKey: key)
    }

    private func resolveDefaults() -> UserDefaults? {
        lock.withLock {
            if let existing = injectedDefaults {
                return existing
            }
            let resolved: UserDefaults?
            if let suiteName {
                resolved = UserDefaults(suiteName: suiteName)
            } else {
                resolved = UserDefaults.standard
            }
            injectedDefaults = resolved
            return resolved
        }
    }
}
