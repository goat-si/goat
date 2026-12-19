import Foundation

/// What the person is looking at, compared before a late create answer opens anything (RN
/// `whereNow(navigation) === tapped`, BotsTabScreen.tsx:653-667). Retained tabs stay mounted, so being mounted
/// is not enough.
public struct BotsScreenLocation: Equatable {
    public let slot: WorkspaceSlot
    public let path: [GoatRoute]
    public let presentationIDs: [UUID]

    @MainActor
    public init(_ navigator: GoatNavigator) {
        slot = navigator.activeSlot
        path = navigator.path
        presentationIDs = navigator.presentations.map(\.id)
    }
}
