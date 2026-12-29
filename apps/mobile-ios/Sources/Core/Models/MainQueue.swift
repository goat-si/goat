import Foundation

/// For callbacks that do not say on which thread they come.
enum MainQueue {
    private static let key = DispatchSpecificKey<Bool>()
    private static let mark: Void = DispatchQueue.main.setSpecific(key: key, value: true)

    /// Whether the main queue runs this code. `Thread.isMainThread` is also true for the work of another queue that the main thread
    /// waits for, and a main-actor check can end the app there.
    static var isCurrent: Bool {
        _ = mark
        return DispatchQueue.getSpecific(key: key) == true
    }

    /// Runs `work` at once on the main queue, and in its next turn from anywhere else.
    static func run(_ work: @escaping @MainActor @Sendable () -> Void) {
        if isCurrent { MainActor.assumeIsolated(work) } else { DispatchQueue.main.async(execute: work) }
    }
}
