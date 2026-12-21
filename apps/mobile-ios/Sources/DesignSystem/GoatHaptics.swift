import Foundation
import Observation
import SwiftUI

#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Semantic tactile feedback events for GOAT 2 Native iOS controls.
public enum GoatHapticEvent: String, CaseIterable, Sendable, Equatable, Hashable {
    case selectionTick
    case tactileStep
    case confirmAction
    case destructiveWarning
    case errorNotice
}

/// Hardware abstraction allowing unit tests to assert exact tactile dispatches without UIKit.
@MainActor
public protocol GoatHapticFeedbackDriver: AnyObject {
    func prepare(for event: GoatHapticEvent)
    func trigger(_ event: GoatHapticEvent)
}

public extension GoatHapticFeedbackDriver {
    func prepare(for event: GoatHapticEvent) {}
}

/// Deterministic no-op driver used on macOS SwiftPM builds and headless tests.
@MainActor
public final class NoOpGoatHapticFeedbackDriver: GoatHapticFeedbackDriver {
    public init() {}

    public func prepare(for event: GoatHapticEvent) {}

    public func trigger(_ event: GoatHapticEvent) {}
}

#if canImport(UIKit) && !os(macOS)
/// UIKit-backed tactile driver reusing feedback generators across scrub/selection ticks.
@MainActor
public final class UIKitGoatHapticFeedbackDriver: GoatHapticFeedbackDriver {
    private lazy var selectionGenerator = UISelectionFeedbackGenerator()
    private lazy var impactGenerator = UIImpactFeedbackGenerator(style: .light)
    private lazy var notificationGenerator = UINotificationFeedbackGenerator()

    public init() {}

    public func prepare(for event: GoatHapticEvent) {
        switch event {
        case .selectionTick:
            selectionGenerator.prepare()
        case .tactileStep:
            impactGenerator.prepare()
        case .confirmAction, .destructiveWarning, .errorNotice:
            notificationGenerator.prepare()
        }
    }

    public func trigger(_ event: GoatHapticEvent) {
        switch event {
        case .selectionTick:
            selectionGenerator.selectionChanged()
        case .tactileStep:
            impactGenerator.impactOccurred(intensity: 0.85)
        case .confirmAction:
            notificationGenerator.notificationOccurred(.success)
        case .destructiveWarning:
            notificationGenerator.notificationOccurred(.warning)
        case .errorNotice:
            notificationGenerator.notificationOccurred(.error)
        }
    }
}
#endif

/// Main-actor safe tactile haptics manager with user mute preference and Reduce Motion suppression.
@Observable
@MainActor
public final class GoatHaptics {
    public static let shared = GoatHaptics()

    /// User preference toggle; when `false`, all tactile events are suppressed.
    public var isEnabled: Bool
    /// When `true` (default), tactile feedback is suppressed while iOS Reduce Motion is active.
    public var respectsReduceMotion: Bool
    /// Optional SwiftUI `@Environment(\.accessibilityReduceMotion)` mirror synced from app root.
    public var accessibilityReduceMotionOverride: Bool?

    private let driver: any GoatHapticFeedbackDriver
    private let reduceMotionProvider: @MainActor () -> Bool

    public init(
        driver: (any GoatHapticFeedbackDriver)? = nil,
        isEnabled: Bool = true,
        respectsReduceMotion: Bool = true,
        reduceMotionProvider: (@MainActor () -> Bool)? = nil
    ) {
        self.driver = driver ?? Self.makeDefaultDriver()
        self.isEnabled = isEnabled
        self.respectsReduceMotion = respectsReduceMotion
        self.accessibilityReduceMotionOverride = nil
        self.reduceMotionProvider = reduceMotionProvider ?? Self.defaultReduceMotionProvider
    }

    public var isMuted: Bool {
        get { !isEnabled }
        set { isEnabled = !newValue }
    }

    public var isSuppressed: Bool {
        let reduceMotionActive = accessibilityReduceMotionOverride ?? reduceMotionProvider()
        return !isEnabled || (respectsReduceMotion && reduceMotionActive)
    }

    /// Resolves the persisted user haptics preference: honors both `goat.preferences` JSON
    /// `"hapticsEnabled"` and explicit `RustPreferencesStore` disable patches so unrelated
    /// Rust preference patches (theme, locale, privacy) never override a persisted `false`.
    public static func resolvePreferredEnabled(
        preferencesJSON: Data? = UserDefaultsPreferenceStorage().loadData(),
        rustPreferences: RustPreferencesStore = .shared
    ) -> Bool {
        let rustEnabled = (try? rustPreferences.snapshot().hapticsEnabled) ?? true
        guard rustEnabled else { return false }
        if let data = preferencesJSON,
           let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let enabled = object["hapticsEnabled"] as? Bool {
            return enabled
        }
        return true
    }

    /// Synchronizes user haptics preference and SwiftUI Reduce Motion state without redundant writes.
    public func syncPreferences(
        isEnabled nextEnabled: Bool? = nil,
        accessibilityReduceMotion nextReduceMotion: Bool? = nil
    ) {
        if let nextEnabled, isEnabled != nextEnabled {
            isEnabled = nextEnabled
        }
        if let nextReduceMotion, accessibilityReduceMotionOverride != nextReduceMotion {
            accessibilityReduceMotionOverride = nextReduceMotion
        }
    }

    public func prepare(_ event: GoatHapticEvent) {
        guard !isSuppressed else { return }
        driver.prepare(for: event)
    }

    public func trigger(_ event: GoatHapticEvent) {
        guard !isSuppressed else { return }
        driver.trigger(event)
    }

    public func selectionTick() {
        trigger(.selectionTick)
    }

    public func tactileStep() {
        trigger(.tactileStep)
    }

    public func confirmAction() {
        trigger(.confirmAction)
    }

    public func destructiveWarning() {
        trigger(.destructiveWarning)
    }

    public func errorNotice() {
        trigger(.errorNotice)
    }

    public static func makeDefaultDriver() -> any GoatHapticFeedbackDriver {
        #if canImport(UIKit) && !os(macOS)
        return UIKitGoatHapticFeedbackDriver()
        #else
        return NoOpGoatHapticFeedbackDriver()
        #endif
    }

    private static var defaultReduceMotionProvider: @MainActor () -> Bool {
        #if canImport(UIKit) && !os(macOS)
        return { UIAccessibility.isReduceMotionEnabled }
        #else
        return { false }
        #endif
    }
}

private struct GoatHapticsEnvironmentKey: EnvironmentKey {
    static let defaultValue: GoatHaptics? = nil
}

public extension EnvironmentValues {
    var goatHaptics: GoatHaptics? {
        get { self[GoatHapticsEnvironmentKey.self] }
        set { self[GoatHapticsEnvironmentKey.self] = newValue }
    }
}
