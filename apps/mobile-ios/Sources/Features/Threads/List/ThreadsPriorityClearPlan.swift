import Foundation

/// RN `ThreadPriorityReadPlan` for Clear read threads (`threadListPriority.ts:256-291`): rows Priority releases and
/// rows it marks read.
public struct ThreadsPriorityClearPlan: Sendable, Equatable {
    public var releaseIDs: [String]
    public var markReadIDs: [String]
    /// Coordinators whose host reads the whole group with one call.
    public var groups: [ThreadGroupReadPlan] = []

    public var isEmpty: Bool { releaseIDs.isEmpty && markReadIDs.isEmpty && groups.isEmpty }
}
