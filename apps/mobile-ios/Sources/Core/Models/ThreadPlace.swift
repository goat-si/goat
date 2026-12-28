import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Where a thread works, in the words of its card. It decides the project or folder that the thread is listed under.
public struct ThreadPlace: Sendable, Equatable, Hashable {
    var projectID, workspaceRoot, worktreePath: String?
    var cwd = ""
    /// The card says whether this is a git checkout. Without a main root it is none.
    var hasCheckout = false, mainRoot: String?
    var repositoryKey, rootCommitSha: String?
    var latestUserMessageMs: Int64?

    init() {}

    init(card: [String: Any]) {
        let text = LiveHostCatalogStore.nonEmpty
        let workspace = card["workspace"] as? [String: Any], checkout = card["checkout"] as? [String: Any]
        projectID = text(card["projectId"])
        workspaceRoot = text(workspace?["root"])
        worktreePath = text(workspace?["worktreePath"])
        cwd = text((card["engine"] as? [String: Any])?["cwd"]) ?? ""
        hasCheckout = checkout != nil
        mainRoot = text(checkout?["mainRoot"])
        repositoryKey = text(card["repositoryKey"])
        rootCommitSha = text(card["rootCommitSha"])
        latestUserMessageMs = LiveGoatCoreClientFrames.parseRFC3339Ms(card["latestUserMessageAt"] as? String)
    }
}

/// A project on one machine.
struct ProjectOnMachine: Sendable, Equatable, Hashable { let machineID, projectID: String }

/// The words of a project's own record, before the app shortened them.
struct ProjectSectionCard: Sendable, Equatable {
    var title: String, hasCustomTitle = false
    var repository: FfiSectionRepository?
    var createdMs, updatedMs: Int64?

    init(title: String) { self.title = title }

    init(project: [String: Any]) {
        let text = LiveHostCatalogStore.nonEmpty
        title = text(project["title"]) ?? text(project["name"]) ?? ""
        hasCustomTitle = project["hasCustomTitle"] as? Bool ?? false
        if let of = project["repositoryIdentity"] as? [String: Any], let key = text(of["canonicalKey"]) {
            let origin = of["origin"] as? [String: Any]
            repository = FfiSectionRepository(
                canonicalKey: key, displayName: text(of["displayName"]), name: text(of["name"]), rootPath: text(of["rootPath"]),
                origin: text(origin?["canonicalKey"]).map { FfiSectionRepositoryOrigin(canonicalKey: $0, displayName: text(origin?["displayName"])) }
            )
        }
        createdMs = LiveGoatCoreClientFrames.parseRFC3339Ms(project["createdAt"] as? String)
        updatedMs = LiveGoatCoreClientFrames.parseRFC3339Ms(project["updatedAt"] as? String)
    }
}

struct ProjectSectionProject: Sendable, Equatable {
    let place: ProjectOnMachine, workspaceRoot: String, card: ProjectSectionCard
}

/// The projects of every computer that sent them.
struct ProjectSectionFacts: Sendable, Equatable {
    var projects: [ProjectSectionProject] = []
    /// The computer that counts as the web's own machine: a folder on it needs no machine name.
    var homeID: String?
}

extension LiveGoatCoreClient {
    func projectSectionFacts() -> ProjectSectionFacts {
        let (hosts, active) = lock.withLock { (machineOrder, activeMachineID) }
        let projects = frames.catalog.liveProjects().filter { !$0.isArchived }.map {
            ProjectSectionProject(
                place: ProjectOnMachine(machineID: $0.environmentID, projectID: $0.id), workspaceRoot: $0.workspaceRoot,
                card: $0.sectionCard ?? ProjectSectionCard(title: $0.title)
            )
        }.sorted { ($0.place.machineID, $0.place.projectID) < ($1.place.machineID, $1.place.projectID) }
        return ProjectSectionFacts(projects: projects, homeID: socketGovernor.currentHomeEnvironmentID ?? active ?? hosts.first)
    }
}
