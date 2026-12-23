import Foundation

/// Where each project of a pull request list continues. The host pages one project at a time, so a list over several
/// projects carries one cursor per project that has more. A project without an entry is finished.
struct PullRequestProjectCursors: Equatable, Sendable {
    private static let field = "projectCursors"

    private(set) var byProject: [String: String] = [:]

    static func key(environmentID: String, projectID: String) -> String { "\(environmentID)|\(projectID)" }

    init() {}

    /// Nil when raw is the plain cursor of a single project.
    init?(raw: String?) {
        guard let raw, let object = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let cursors = object[Self.field] as? [String: String] else { return nil }
        byProject = cursors
    }

    subscript(key: String) -> String? {
        get { byProject[key] }
        set { byProject[key] = newValue }
    }

    /// The cursors of computers that are not in environmentIDs.
    func outside(environmentIDs: Set<String>) -> PullRequestProjectCursors {
        var rest = PullRequestProjectCursors()
        rest.byProject = byProject.filter { key, _ in !environmentIDs.contains { key.hasPrefix("\($0)|") } }
        return rest
    }

    var encoded: String? {
        byProject.isEmpty ? nil : LiveGoatCoreClientProjections.encodeJSON([Self.field: byProject])
    }
}
