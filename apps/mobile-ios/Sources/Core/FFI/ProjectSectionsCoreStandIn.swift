#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for the records of project_sections_ffi.rs where the Rust core is not linked, which is only "swift test" on a Mac. The
// app never compiles this part. The rule has no stand-in: tests on a Mac script its answer, and the tests in the Simulator use the
// core's own.

struct FfiSectionRepositoryOrigin: Sendable, Equatable, Hashable {
    var canonicalKey: String
    var displayName: String?
}

struct FfiSectionRepository: Sendable, Equatable, Hashable {
    var canonicalKey: String
    var displayName: String?
    var name: String?
    var rootPath: String?
    var origin: FfiSectionRepositoryOrigin?
}

struct FfiSectionProject: Sendable, Equatable, Hashable {
    var nodeId: String?
    var id: String
    var title: String
    var hasCustomTitle: Bool
    var workspaceRoot: String
    var repository: FfiSectionRepository?
    var createdMs: Int64?
    var updatedMs: Int64?
}

enum FfiSectionCheckout: Sendable, Equatable, Hashable { case notReported, outsideRepository, mainRoot(path: String) }

struct FfiSectionThread: Sendable, Equatable, Hashable {
    var id: String
    var nodeId: String?
    var projectId: String?
    var workspaceRoot: String?
    var cwd: String
    var worktreePath: String?
    var checkout: FfiSectionCheckout
    var repositoryKey: String?
    var rootCommitSha: String?
    var isPinned: Bool
    var isSnoozed: Bool
    var createdMs: Int64?
    var updatedMs: Int64?
    var latestUserMessageMs: Int64?
}

struct FfiSectionMachine: Sendable, Equatable, Hashable { var nodeId: String, name: String }
enum FfiProjectSectionKind: Sendable, Equatable, Hashable { case project, folder, noProject }
struct FfiSectionProjectRef: Sendable, Equatable, Hashable {
    var nodeId: String?
    var projectId: String
}

struct FfiProjectSection: Sendable, Equatable, Hashable {
    var key: String
    var kind: FfiProjectSectionKind
    var label: String
    var machineName: String?
    var pathHint: String?
    var projects: [FfiSectionProjectRef]
    var threadIds: [String]
}
#endif

/// Puts the threads under their projects: the projects, the threads, the machines, the order of the projects and that of the
/// threads in each of them.
typealias ProjectSectionsRule = @Sendable (
    [FfiSectionProject], [FfiSectionThread], [FfiSectionMachine], FfiThreadOrder, FfiThreadOrder
) -> [FfiProjectSection]

enum ProjectSectionsCore {
    /// The rule of the web sidebar. Nil where the core is not linked, and there the list has no project view.
    static let rule: ProjectSectionsRule? = {
        #if canImport(GoatClientCore)
        return { projectSections(projects: $0, threads: $1, machines: $2, projectOrder: $3, threadOrder: $4) }
        #else
        return nil
        #endif
    }()
}
