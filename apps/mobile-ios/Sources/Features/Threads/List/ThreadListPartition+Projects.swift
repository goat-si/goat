import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The project view as the person left it, and what the computers said about it.
struct ThreadProjectView: Sendable, Equatable {
    var facts = ProjectSectionFacts()
    var fill = MainListGroupFills()
    /// Nil until the person, or a long list, closed one.
    var closedKeys: Set<String>?
    /// How many quiet threads each open project lists.
    var limits: [String: Int] = [:]
    /// An older computer has more threads than it sent.
    var hasUnloadedPages = false
}

/// The name of a project over its threads.
public struct ThreadProjectHeaderModel: Sendable, Equatable {
    let key: String
    /// Nil for the threads without a project.
    let label: String?
    /// The machine or the path, which tells sections of the same name apart.
    let note: String?
    let count: Int
    /// More threads may belong here than the phone holds yet.
    let isAtLeast: Bool
    /// What waits, runs and has news in it.
    let counts: LaunchedGroupCounts
    let isExpanded: Bool
    let groupIDs: [FfiFillGroupId]
}

/// The last row of an open project that has more threads.
public struct ThreadProjectMoreModel: Sendable, Equatable {
    let key: String
    let paging: ThreadListPaging
    /// The computers hold back more of it.
    let canFill: Bool
    let groupIDs: [FfiFillGroupId]
}

/// What the rest of the list needs to know of the projects.
struct ThreadProjectsState: Sendable, Equatable {
    var closedKeys: Set<String> = []
    /// A project says itself that its threads did not come.
    var showsFailure = false
    /// The computers hold back threads whose project nobody knows yet.
    var hasMoreOutside = false
}

/// How far the groups of the main list were read.
struct MainListGroupFills: Sendable, Equatable {
    struct Group: Sendable, Equatable { let id: FfiFillGroupId, machineID: String, row: FfiMainGroup, state: FfiFillState, isStale: Bool }
    var groups: [Group] = []
    /// The machines whose threads come group by group, and those of them that named every group under no thread.
    var machines: Set<String> = [], topLevel: Set<String> = []
    var isLoading = false
}
