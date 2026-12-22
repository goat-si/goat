import Foundation
import Observation

@Observable
@MainActor
public final class ThreadQueueHoldState {
    public internal(set) var isHeld = false
    public internal(set) var isBusy = false
    public internal(set) var showsConflict = false

    public init() {}
}

@MainActor
extension ThreadDetailViewModel {
    private static let holdStates = NSMapTable<ThreadDetailViewModel, ThreadQueueHoldState>.weakToStrongObjects()

    public var queueHoldState: ThreadQueueHoldState {
        if let existing = Self.holdStates.object(forKey: self) { return existing }
        let created = ThreadQueueHoldState()
        Self.holdStates.setObject(created, forKey: self)
        return created
    }

    public var canHoldQueue: Bool { false }

    public func refreshQueueHold() async {}

    @discardableResult
    public func setQueueHeld(_ held: Bool) async -> Bool { false }
}

public enum ThreadQueueHoldL10n {
    public static func holdButton(held: Bool, locale: Locale) -> String { "" }
    public static func holdAccessibility(held: Bool, locale: Locale) -> String { "" }
    public static func heldBadge(locale: Locale) -> String { "" }
    public static func conflict(locale: Locale) -> String { "" }
    public static func queuedCount(_ count: Int, locale: Locale) -> String { "" }
}
