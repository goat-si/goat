import Foundation

// RN: packages/goat2-client/src/forge-definitions/git.ts:1-90 and definition.ts:691-700.
public func repositoryCanonicalKey(from remoteURL: String) -> String {
    let raw = remoteURL.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    var host = ""
    var path = ""
    if let url = URLComponents(string: raw), let scheme = url.scheme,
       ["http", "https", "ssh", "git"].contains(scheme), let hostname = url.host {
        host = hostname
        path = url.percentEncodedPath
    } else if let colon = raw.firstIndex(of: ":"), !raw[..<colon].contains("/") {
        host = String(raw[..<colon].split(separator: "@").last ?? "")
        path = String(raw[raw.index(after: colon)...])
    }
    var segments = path.split(separator: "/").map { String($0) }
    guard !host.isEmpty, segments.count > 1 else {
        var value = raw.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if value.hasSuffix(".git") { value.removeLast(4) }
        return value
    }
    segments = segments.map { segment in
        (segment.removingPercentEncoding ?? segment).addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_.!~*'()")))?.lowercased() ?? segment
    }
    let azure = host == "dev.azure.com" || host.hasSuffix(".dev.azure.com") || host.hasSuffix(".visualstudio.com")
    if (host == "ssh.dev.azure.com" || host == "vs-ssh.visualstudio.com"), segments.count == 4, segments[0] == "v3" {
        host = host == "ssh.dev.azure.com" ? "dev.azure.com" : segments[1] + ".visualstudio.com"
        segments = host == "dev.azure.com" ? [segments[1], segments[2], "_git", segments[3]] : [segments[2], "_git", segments[3]]
    } else if !azure, segments[segments.count - 1].hasSuffix(".git") {
        segments[segments.count - 1].removeLast(4)
    }
    if host == "ssh.bitbucket.org" || host == "altssh.bitbucket.org" { host = "bitbucket.org" }
    if host == "altssh.gitlab.com" { host = "gitlab.com" }
    return host + "/" + segments.joined(separator: "/")
}

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

public struct AddProjectProviderOption: Identifiable, Sendable, Equatable {
    public var id: String
    public var label: String
    public var hint: String
    public var isReady: Bool
    public var readinessHint: String?

    public init(id: String, label: String, hint: String, isReady: Bool, readinessHint: String? = nil) {
        self.id = id
        self.label = label
        self.hint = hint
        self.isReady = isReady
        self.readinessHint = readinessHint
    }
}

public struct AddProjectEnvironment: Identifiable, Sendable, Equatable {
    public var id: String
    public var label: String
    public var isConnected: Bool
    public var displayURL: String?
    public var isWindows: Bool
    public var newProjectsRoot: String?
    /// The computer makes a project from its title alone, in a folder it chooses.
    public var createsByTitle = false
    public var canOperate: Bool
    public var canWriteSourceControl: Bool
    public var isPenSocket: Bool
    public var providers: [AddProjectProviderOption]
    public var activeProjectRoot: String?
    /// Ready, offered providers that can host a new repository, with the owner placement the host derived
    /// (RN packages/client-runtime/src/operations/projects.ts:291-307, getNewProjectPublishTargets).
    public var newProjectPublishTargets: [NewProjectPublishTarget]
    /// RN EnvironmentOption.baseDirectory: seeds the path field (getAddProjectInitialQuery).
    public var baseDirectory: String?
    /// The connection's filesystem:read and filesystem:write scopes (folder browsing, New folder).
    public var canReadFilesystem: Bool
    public var canWriteFilesystem: Bool
    /// RN EnvironmentOption.supportsCloneTracking: the host runs a tracked clone the draft can follow.
    public var supportsCloneTracking: Bool

    public init(
        id: String,
        label: String,
        isConnected: Bool,
        displayURL: String? = nil,
        isWindows: Bool = false,
        newProjectsRoot: String? = nil,
        canOperate: Bool,
        canWriteSourceControl: Bool,
        isPenSocket: Bool = false,
        providers: [AddProjectProviderOption] = [],
        activeProjectRoot: String? = nil,
        newProjectPublishTargets: [NewProjectPublishTarget] = [],
        baseDirectory: String? = nil,
        canReadFilesystem: Bool = false,
        canWriteFilesystem: Bool = false,
        supportsCloneTracking: Bool = false
    ) {
        self.id = id
        self.label = label
        self.isConnected = isConnected
        self.displayURL = displayURL
        self.isWindows = isWindows
        self.newProjectsRoot = newProjectsRoot
        self.canOperate = canOperate
        self.canWriteSourceControl = canWriteSourceControl
        self.isPenSocket = isPenSocket
        self.providers = providers
        self.activeProjectRoot = activeProjectRoot
        self.newProjectPublishTargets = newProjectPublishTargets
        self.baseDirectory = baseDirectory
        self.canReadFilesystem = canReadFilesystem
        self.canWriteFilesystem = canWriteFilesystem
        self.supportsCloneTracking = supportsCloneTracking
    }
}

extension AddProjectEnvironment {
    var offersNewProject: Bool { newProjectsRoot != nil || createsByTitle }
}

/// One place a new project's repository can be published (RN NewProjectPublishTarget, projects.ts:286-289).
public struct NewProjectPublishTarget: Identifiable, Sendable, Equatable {
    /// Source control provider kind, e.g. "github".
    public var id: String
    public var label: String
    public var owner: String?

    public init(id: String, label: String, owner: String?) {
        self.id = id
        self.label = label
        self.owner = owner
    }
}

public enum AddProjectSourceKind: Hashable, Sendable {
    case newProject
    case localFolder
    case gitURL
    case provider(String)
}

public struct AddProjectSourceRow: Sendable, Equatable {
    public var kind: AddProjectSourceKind
    public var title: String
    public var subtitle: String
    public var isEnabled: Bool

    public init(kind: AddProjectSourceKind, title: String, subtitle: String, isEnabled: Bool) {
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.isEnabled = isEnabled
    }
}

public enum AddProjectPathResolution: Equatable, Sendable {
    case valid(String)
    case invalid(String)
}

public struct AddProjectRepositoryRef: Sendable, Equatable {
    public var title: String
    public var remoteURL: String

    public init(title: String, remoteURL: String) {
        self.title = title
        self.remoteURL = remoteURL
    }
}

/// The computer refuses `clone_project` from a phone (phone_policy.rs, CloneProject), so a clone row says where it works.
private func cloneRowTitle(_ title: String, desktopOnly: Bool) -> String {
    guard desktopOnly else { return title }
    return GoatL10n.sourceText("\(title) (desktop only)", ko: "\(title) (데스크톱 전용)")
}

// RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:285-418
public func addProjectSourceRows(for env: AddProjectEnvironment) -> [AddProjectSourceRow] {
    var rows: [AddProjectSourceRow] = []
    if env.offersNewProject {
        rows.append(
            AddProjectSourceRow(
                kind: .newProject,
                title: ProjectCopy.newProject,
                subtitle: ProjectCopy.newProjectSubtitle,
                isEnabled: env.isConnected
            )
        )
    }
    rows.append(
        AddProjectSourceRow(
            kind: .localFolder,
            title: ProjectCopy.localFolder,
            subtitle: env.canOperate ? ProjectCopy.browseFolder : ProjectCopy.cannotAdd,
            isEnabled: env.isConnected && env.canOperate
        )
    )
    let canClone = env.isConnected && !env.isPenSocket && env.canWriteSourceControl && env.canOperate
    let gitReady = canClone
    rows.append(
        AddProjectSourceRow(
            kind: .gitURL,
            title: cloneRowTitle(ProjectCopy.gitURL, desktopOnly: env.isPenSocket),
            subtitle: gitReady ? ProjectCopy.gitURLSubtitle : ProjectCopy.cannotClone,
            isEnabled: gitReady
        )
    )
    for provider in env.providers {
        let ready = canClone && provider.isReady
        let subtitle: String
        if !canClone {
            subtitle = ProjectCopy.cannotClone
        } else if !provider.isReady {
            subtitle = provider.readinessHint ?? ""
        } else {
            subtitle = GoatL10n.sourceText("Clone \(provider.label) \(provider.hint)")
        }
        rows.append(
            AddProjectSourceRow(
                kind: .provider(provider.id),
                title: cloneRowTitle(GoatL10n.sourceText("\(provider.label) repository"), desktopOnly: env.isPenSocket),
                subtitle: subtitle,
                isEnabled: ready
            )
        )
    }
    return rows
}

// RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:301
public func shouldShowAddProjectEnvironments(_ environments: [AddProjectEnvironment], selectedID: String?) -> Bool {
    if environments.count > 1 { return true }
    guard let selectedID, let selected = environments.first(where: { $0.id == selectedID }) else { return false }
    return !selected.isConnected
}

// RN: packages/client-runtime/src/operations/projects.ts:362-378
// Windows-path regex: packages/goat2-client/src/shared/path.ts:1-2 (`^[a-zA-Z]:([/\\]|$)` or a `\\` UNC prefix).
public func resolveAddProjectPath(_ raw: String, isWindowsHost: Bool, activeProjectRoot: String?) -> AddProjectPathResolution {
    let rawPath = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if rawPath.isEmpty { return .invalid(ProjectCopy.enterPath) }
    let platform = isWindowsHost ? "win" : ""
    if isUnsupportedWindowsProjectPath(rawPath, platform: platform) {
        return .invalid(ProjectCopy.windowsPath)
    }
    if isExplicitRelativeProjectPath(rawPath) && (activeProjectRoot == nil || activeProjectRoot?.isEmpty == true) {
        return .invalid(ProjectCopy.relativePath)
    }
    let path = resolveProjectPathForDispatch(rawPath, cwd: activeProjectRoot)
    if path.isEmpty { return .invalid(ProjectCopy.enterPath) }
    return .valid(path)
}

private func isWindowsPlatform(_ platform: String) -> Bool {
    guard let regex = try? NSRegularExpression(pattern: "^win(dows)?", options: [.caseInsensitive]) else { return false }
    let range = NSRange(platform.startIndex..., in: platform)
    return regex.firstMatch(in: platform, range: range) != nil
}

func isWindowsDrivePath(_ value: String) -> Bool {
    guard let regex = try? NSRegularExpression(pattern: "^[a-zA-Z]:([/\\\\]|$)" ) else { return false }
    let range = NSRange(value.startIndex..., in: value)
    return regex.firstMatch(in: value, range: range) != nil
}

func isUncPath(_ value: String) -> Bool {
    value.hasPrefix("\\\\")
}

func isWindowsAbsolutePath(_ value: String) -> Bool {
    isUncPath(value) || isWindowsDrivePath(value)
}

private func isUnsupportedWindowsProjectPath(_ value: String, platform: String) -> Bool {
    isWindowsAbsolutePath(value) && !isWindowsPlatform(platform)
}

private func isExplicitRelativeProjectPath(_ value: String) -> Bool {
    value == "." || value == ".." || value.hasPrefix("./") || value.hasPrefix("../") || value.hasPrefix(".\\") || value.hasPrefix("..\\")
}

private func isRootPath(_ value: String) -> Bool {
    if value == "/" || value == "\\" { return true }
    guard let regex = try? NSRegularExpression(pattern: "^[a-zA-Z]:[/\\\\]$") else { return false }
    let range = NSRange(value.startIndex..., in: value)
    return regex.firstMatch(in: value, range: range) != nil
}

private func trimTrailingPathSeparators(_ value: String) -> String {
    if value.isEmpty || isRootPath(value) { return value }
    let pattern = value.hasPrefix("/") ? "/+$" : "[\\\\/]+$"
    guard let regex = try? NSRegularExpression(pattern: pattern) else { return value }
    let range = NSRange(value.startIndex..., in: value)
    let trimmed = regex.stringByReplacingMatches(in: value, range: range, withTemplate: "")
    if trimmed.isEmpty { return value }
    if let drive = try? NSRegularExpression(pattern: "^[a-zA-Z]:$"),
       drive.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)) != nil {
        return trimmed + "\\"
    }
    return trimmed
}

func normalizeProjectPathForDispatch(_ value: String) -> String {
    trimTrailingPathSeparators(value.trimmingCharacters(in: .whitespacesAndNewlines))
}

func normalizeProjectPathForComparison(_ value: String) -> String {
    let normalized = normalizeProjectPathForDispatch(value)
    if isWindowsDrivePath(normalized) || isUncPath(normalized) {
        return normalized.replacingOccurrences(of: "/", with: "\\").lowercased()
    }
    return normalized
}

private func resolveProjectPathForDispatch(_ value: String, cwd: String?) -> String {
    let trimmedValue = value.trimmingCharacters(in: .whitespacesAndNewlines)
    if !isExplicitRelativeProjectPath(trimmedValue) || cwd == nil || cwd?.isEmpty == true {
        return normalizeProjectPathForDispatch(trimmedValue)
    }
    guard let cwd, let absolute = splitAbsolutePath(normalizeProjectPathForDispatch(cwd)) else {
        return normalizeProjectPathForDispatch(trimmedValue)
    }
    var segments = absolute.segments
    for segment in trimmedValue.split(whereSeparator: { $0 == "/" || $0 == "\\" }) {
        if segment.isEmpty || segment == "." { continue }
        if segment == ".." {
            if !segments.isEmpty { segments.removeLast() }
            continue
        }
        segments.append(String(segment))
    }
    let joined = segments.joined(separator: absolute.separator)
    let combined = joined.isEmpty ? absolute.root : absolute.root + joined
    return normalizeProjectPathForDispatch(combined)
}

struct AbsolutePathParts {
    var root: String
    var separator: String
    var segments: [String]
}

func splitAbsolutePath(_ value: String) -> AbsolutePathParts? {
    if isWindowsDrivePath(value) {
        let root = String(value.prefix(2)) + "\\"
        let rest = String(value.dropFirst(root.count))
        return AbsolutePathParts(root: root, separator: "\\", segments: splitPathSegments(rest))
    }
    if isUncPath(value) {
        let segments = splitPathSegments(value)
        guard segments.count >= 2 else { return nil }
        let root = "\\\\" + segments[0] + "\\" + segments[1] + "\\"
        return AbsolutePathParts(root: root, separator: "\\", segments: Array(segments.dropFirst(2)))
    }
    if value.hasPrefix("/") {
        return AbsolutePathParts(root: "/", separator: "/", segments: splitPathSegments(String(value.dropFirst())))
    }
    return nil
}

private func splitPathSegments(_ value: String) -> [String] {
    value.split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init).filter { !$0.isEmpty }
}


