import Foundation
import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The saved settings that change how a thread reads, for code that has no `SettingsPreferences` at hand: static feed
/// styles and the markdown parser, which also runs off the main actor. It reads the document Settings writes and follows
/// every change to it. A view that reads a value here redraws when that value changes.
public final class GoatReadingPreferences: Observable, @unchecked Sendable {
    public static let shared = GoatReadingPreferences()

    private struct Values: Equatable {
        var inAppBaseSize: Int?
        var rendersMath = true
        var toolCallVisibility = SettingsToolCallVisibility.showAll
        var systemTextSize = DynamicTypeSize.large
    }

    private let registrar = ObservationRegistrar()
    private let storage: UserDefaultsPreferenceStorage
    private let lock = NSLock()
    private var values = Values()
    private var decodedData: Data?
    private var observers: [any NSObjectProtocol] = []

    init(defaults: UserDefaults = .standard) {
        storage = UserDefaultsPreferenceStorage(defaults: defaults)
        decodedData = storage.loadData()
        values = Self.decode(decodedData, systemTextSize: .large)
        observers.append(NotificationCenter.default.addObserver(
            forName: UserDefaults.didChangeNotification, object: defaults, queue: nil
        ) { [weak self] _ in self?.onMain { $0.reloadDocument() } })
        #if canImport(UIKit)
        observers.append(NotificationCenter.default.addObserver(
            forName: UIContentSizeCategory.didChangeNotification, object: nil, queue: nil
        ) { [weak self] _ in self?.onMain { $0.reloadSystemTextSize() } })
        onMain { $0.reloadSystemTextSize() }
        #endif
    }

    deinit { observers.forEach(NotificationCenter.default.removeObserver) }

    /// Settings > Appearance > Text size, nil until the user chooses one.
    public var inAppBaseSize: Int? { read(\.inAppBaseSize, \.inAppBaseSize) }
    /// Settings > Appearance > Render math.
    public var rendersMath: Bool { read(\.rendersMath, \.rendersMath) }
    /// Settings > Threads > Tool calls.
    public var toolCallVisibility: SettingsToolCallVisibility { read(\.toolCallVisibility, \.toolCallVisibility) }
    /// The system's text size, which the app root hides from its views once an in-app size is set.
    public var systemTextSize: DynamicTypeSize { read(\.systemTextSize, \.systemTextSize) }

    /// Metrics for code outside a view.
    public var metrics: GoatDynamicTypeMetrics {
        GoatDynamicTypeMetrics(dynamicTypeSize: systemTextSize, inAppBaseSize: inAppBaseSize)
    }

    /// Metrics for a view with `environmentSize`. The app root replaces that size with the in-app one
    /// (`settingsTextSize`), so once an in-app size is set the system's size is read here instead.
    public func metrics(for environmentSize: DynamicTypeSize) -> GoatDynamicTypeMetrics {
        inAppBaseSize == nil ? GoatDynamicTypeMetrics(dynamicTypeSize: environmentSize) : metrics
    }

    func setSystemTextSize(_ size: DynamicTypeSize) {
        var next = lock.withLock { values }
        next.systemTextSize = size
        apply(next)
    }

    private func read<Value>(
        _ observed: KeyPath<GoatReadingPreferences, Value>, _ stored: KeyPath<Values, Value>
    ) -> Value {
        registrar.access(self, keyPath: observed)
        return lock.withLock { values[keyPath: stored] }
    }

    /// Settings writes on the main queue and is followed at once. Other writers of `UserDefaults` may be anywhere.
    private func onMain(_ work: @escaping @MainActor @Sendable (GoatReadingPreferences) -> Void) {
        MainQueue.run { work(self) }
    }

    @MainActor
    private func reloadDocument() {
        let data = storage.loadData()
        // This runs for every change to any default, so an unchanged document is not decoded again.
        let isNew = lock.withLock {
            defer { decodedData = data }
            return data != decodedData
        }
        guard isNew else { return }
        apply(Self.decode(data, systemTextSize: lock.withLock { values.systemTextSize }))
    }

    #if canImport(UIKit)
    @MainActor
    private func reloadSystemTextSize() {
        if let size = DynamicTypeSize(UIApplication.shared.preferredContentSizeCategory) { setSystemTextSize(size) }
    }
    #endif

    private func apply(_ next: Values) {
        let old = lock.withLock { values }
        guard next != old else { return }
        mutating(\.inAppBaseSize, \.inAppBaseSize, old, next) {
            mutating(\.rendersMath, \.rendersMath, old, next) {
                mutating(\.toolCallVisibility, \.toolCallVisibility, old, next) {
                    mutating(\.systemTextSize, \.systemTextSize, old, next) {
                        lock.withLock { values = next }
                        // Built text keeps the size and the formulas it was built with.
                        ThreadRNFeedStyle.trimTextCaches()
                    }
                }
            }
        }
    }

    /// Runs \`body\`, telling the readers of \`observed\` when that value changes.
    private func mutating<Value: Equatable>(
        _ observed: KeyPath<GoatReadingPreferences, Value>, _ stored: KeyPath<Values, Value>,
        _ old: Values, _ next: Values, _ body: () -> Void
    ) {
        if old[keyPath: stored] == next[keyPath: stored] { body() } else {
            registrar.withMutation(of: self, keyPath: observed, body)
        }
    }

    private static func decode(_ data: Data?, systemTextSize: DynamicTypeSize) -> Values {
        let object = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
        let document = SettingsPreferenceDocument(jsonObject: object)
        let sizeIsSet = document.baseFontSize != nil || document.markdownFontSize != nil
        return Values(
            inAppBaseSize: sizeIsSet ? document.resolvedBaseFontSize : nil,
            rendersMath: document.resolvedMathRenderingEnabled,
            toolCallVisibility: document.resolvedToolCallVisibility,
            systemTextSize: systemTextSize
        )
    }
}
