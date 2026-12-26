import Foundation

/// RN `projectFolderLabel` (`packages/contracts-rs/src/folderPlacement.ts:55-71`): a display name only. A renamed title
/// wins, else the folder; a managed checkout (`worktrees/<repository>/<lane>`) shows its repository; a UUID, a bare
/// drive or an unknown project shows nothing.
public enum ThreadProjectLabel {
    /// Strips GOAT's internal bare-repository cache suffix (`<repo>--<sha256_12>.git` from
    /// `goat2-host-worktree/src/worktree/managed_repo.rs`, or `<repo>--<sha256_12>` when `.git`
    /// was stripped for a managed worktree parent folder). Display name only.
    public static func stripManagedBareRepoSuffix(_ text: String) -> String {
        let ns = text as NSString
        let range = NSRange(location: 0, length: ns.length)
        guard let match = bareRepoSuffixRegex.firstMatch(in: text, options: [], range: range),
              match.numberOfRanges > 1 else {
            return text
        }
        return ns.substring(with: match.range(at: 1))
    }

    public static func folderLabel(_ path: String?, _ title: String?) -> String? {
        let parts = (path?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "")
            .split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init)
        let leaf = parts.last
        if let name = title?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty, name != leaf, !isUUID(name) {
            let cleaned = stripManagedBareRepoSuffix(name)
            return isUUID(cleaned) ? nil : cleaned
        }
        guard let leaf, !isDrive(leaf) else { return nil }
        let managed = parts.count >= 3 && parts[parts.count - 3].lowercased() == "worktrees"
            && (isUUID(leaf) || isGeneratedLane(leaf) || parts.dropLast(3).contains(where: isGoatDataFolder))
        let rawFolder = managed ? parts[parts.count - 2] : leaf
        let folder = stripManagedBareRepoSuffix(rawFolder)
        return isUUID(folder) ? nil : folder
    }

    private static let bareRepoSuffixRegex: NSRegularExpression = {
        do {
            return try NSRegularExpression(pattern: "^(.+)--[0-9a-f]{12}(?:\\.git)?$", options: [.caseInsensitive])
        } catch {
            preconditionFailure("Invalid bareRepoSuffixRegex: \(error)")
        }
    }()

    static func isUUID(_ text: String) -> Bool {
        text.range(of: "^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$", options: [.regularExpression, .caseInsensitive]) != nil
    }

    private static func isDrive(_ text: String) -> Bool {
        text.range(of: "^[a-z]:$", options: [.regularExpression, .caseInsensitive]) != nil
    }

    private static func isGeneratedLane(_ text: String) -> Bool {
        text.range(of: "-[a-f0-9]{16}(?:-[0-9]+)?$", options: [.regularExpression, .caseInsensitive]) != nil
    }

    private static func isGoatDataFolder(_ text: String) -> Bool {
        text.range(of: "^\\.(?:goat2?|t3)(?:-.*)?$", options: [.regularExpression, .caseInsensitive]) != nil
    }
}

/// A project the filter offers: keyed by project id, shown by its folder label.
public struct ThreadProjectOption: Hashable, Sendable {
    /// Sentinel filter key for scratch / no-project threads (RN `No project` filter menu option).
    public static let noProjectKey = "__goat_no_project__"

    public let key: String
    private let name: String
    /// The label as shown. Threads without a project are named in the language the app has now.
    public var label: String { key == Self.noProjectKey ? GoatL10n.sourceText("No project") : name }
    public var displayLabel: String { label }
    /// All per-machine project keys (`"<env>:<projectID>"`) unified under this option (PR #6936).
    public let memberProjectKeys: Set<String>
    /// Canonical lowercase `repositoryIdentity` when this option unifies checkouts across machines.
    public let repositoryIdentity: String?

    public init(
        key: String,
        label: String,
        memberProjectKeys: Set<String> = [],
        repositoryIdentity: String? = nil
    ) {
        self.key = key
        self.name = label
        self.memberProjectKeys = memberProjectKeys.isEmpty ? [key] : memberProjectKeys
        self.repositoryIdentity = repositoryIdentity
    }
}

extension ThreadSummary {
    /// True when the thread belongs to RN's scratch ("No project") bucket rather than a named project.
    public var isScratchProject: Bool {
        if projectID == newTaskNoProjectStartLocationID { return true }
        if projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines) == "No project" { return true }
        let hasWorkspaceRoot = projectWorkspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
        return projectID.isEmpty && projectName.isEmpty && !hasWorkspaceRoot
    }

    /// The filter key: environment and project id as RN keys a project (`threadListV2.ts:476-500`), or the older
    /// project name when a client sends no id.
    public var projectKey: String { projectID.isEmpty ? projectName : "\(machineID):\(projectID)" }

    /// RN's row folder label. With the joined project record it reads the record; without one it reads the older
    /// project name, which a live client fills with the project id, so a UUID shows nothing.
    public var projectLabel: String? {
        if projectTitle != nil || projectWorkspaceRoot != nil {
            return ThreadProjectLabel.folderLabel(projectWorkspaceRoot, projectTitle)
        }
        return ThreadProjectLabel.folderLabel(nil, projectName)
    }

    /// RN's row origin (`thread-list-v2-row-meta.tsx:119`): the workspace folder first, the project title only without
    /// one; never an id. The filter keeps `projectLabel` (the title first, `homeThreadList.ts:170-180`).
    public var rowProjectLabel: String? {
        if projectTitle != nil || projectWorkspaceRoot != nil {
            if let folder = ThreadProjectLabel.folderLabel(projectWorkspaceRoot, nil) { return folder }
            return ThreadProjectLabel.folderLabel(nil, projectTitle)
        }
        return ThreadProjectLabel.folderLabel(nil, projectName)
    }
}

/// The row's second line: the project folder, then the machine (RN `ThreadListV2RowOrigin`, environment label).
enum ThreadRowOrigin {
    static func text(for thread: ThreadSummary, remoteMachineName: String?) -> String {
        var parts = [thread.rowProjectLabel ?? "", thread.machineName].filter { !$0.isEmpty }
        if let remote = remoteMachineName, !parts.contains(remote) { parts.append(remote) }
        return parts.joined(separator: " · ")
    }

    /// RN's meta line split (`thread-list-v2-items.tsx:987-1262`): the project origin takes the flexible leading space,
    /// and the machine label follows the pull request badge at the trailing edge. The label is RN `threadMachineLabel`
    /// (`threadMachine.ts:32-37`, `HomeScreen.tsx:701-706`): the remote machine, else this machine only when more than
    /// one machine is connected.
    static func meta(for thread: ThreadSummary, remoteMachineName: String?, showsMachine: Bool = true) -> ThreadRowMeta {
        let environment: String
        if let remote = remoteMachineName, !remote.isEmpty {
            environment = remote
        } else {
            environment = showsMachine ? thread.machineName : ""
        }
        return ThreadRowMeta(origin: thread.rowProjectLabel ?? "", environment: environment)
    }
}

struct ThreadRowMeta: Equatable {
    let origin: String
    let environment: String
}
