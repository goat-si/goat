import Foundation

/// Matches a link path against the RN `linking` patterns in `GoatRouteName.linkingPath`.
enum GoatLinkMatcher {
    struct Match: Equatable {
        let name: GoatRouteName
        let params: [String: String]
        let pattern: String
    }

    /// The best match: the pattern with the most literal segments wins, like React Navigation's ranking.
    static func match(_ segments: [String]) -> Match? {
        var best: (match: Match, literals: Int)?
        for name in GoatRouteName.allCases {
            var patterns = (name.linkingPath.map { [$0] } ?? []) + name.linkingAliases
            if name == .goatBot {
                patterns.append(contentsOf: ["bot/:environmentId/:botId", "bot/:botId"])
            }
            for pattern in patterns {
                guard let params = bind(pattern: pattern, to: segments) else { continue }
                let literals = pattern.split(separator: "/").filter { !$0.hasPrefix(":") }.count
                if best == nil || literals > best!.literals {
                    best = (Match(name: name, params: params, pattern: pattern), literals)
                }
            }
        }
        return best?.match
    }

    /// Binds `:name`, `:name?` (optional) and `:name*` (rest of the path) segments.
    static func bind(pattern: String, to segments: [String]) -> [String: String]? {
        let parts = pattern.split(separator: "/").map(String.init)
        var params: [String: String] = [:]
        var index = 0
        for part in parts {
            if part.hasPrefix(":") {
                var key = String(part.dropFirst())
                if key.hasSuffix("*") {
                    key.removeLast()
                    let rest = segments[index...].joined(separator: "/")
                    guard !rest.isEmpty else { return nil }
                    params[key] = rest.removingPercentEncoding ?? rest
                    return params
                }
                let optional = key.hasSuffix("?")
                if optional { key.removeLast() }
                if index < segments.count, !segments[index].isEmpty {
                    params[key] = segments[index].removingPercentEncoding ?? segments[index]
                    index += 1
                } else if !optional {
                    return nil
                }
            } else {
                guard index < segments.count, segments[index] == part else { return nil }
                index += 1
            }
        }
        return index == segments.count ? params : nil
    }

    /// Builds the typed route for a match. Returns `nil` when a required typed param is missing or invalid.
    static func route(for match: Match, query: [String: String]) -> GoatRoute? {
        let p = match.params
        func ref() -> GoatThreadRef? {
            guard let environmentId = p["environmentId"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  let threadId = p["threadId"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !environmentId.isEmpty, !threadId.isEmpty else { return nil }
            return GoatThreadRef(environmentId: environmentId, threadId: threadId)
        }
        // RN ThreadFiles / ThreadFile also read machine, project, folder and project name from the query
        // (`ThreadFilesRouteScreen.tsx:248-289`).
        func filesContext(projectId: String? = nil) -> GoatFilesContext? {
            GoatFilesContext.fromRouteParams(
                environmentId: p["environmentId"],
                machineId: query["machineId"],
                threadId: p["threadId"],
                projectId: projectId ?? query["projectId"],
                cwd: query["cwd"],
                projectName: query["projectName"]
            )
        }
        switch match.name {
        case .mediaStudio: return p["environmentId"].map { .mediaStudio(environmentId: $0) }
        case .notes: return .notes
        case .note:
            guard let environmentId = p["environmentId"], let path = p["path"] else { return nil }
            return .note(environmentId: environmentId, path: path)
        case .decisions: return .decisions
        case .pullRequests: return .pullRequests
        case .pullRequest:
            guard let environmentId = p["environmentId"], let projectId = p["projectId"],
                  let repository = p["repository"], let number = p["number"].flatMap(Int.init),
                  // A repository may hold encoded slashes (GitLab groups), but never climb out of its place.
                  !repository.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains(where: { $0 == ".." || $0 == "." })
            else { return nil }
            return .pullRequest(environmentId: environmentId, projectId: projectId, repository: repository, number: number)
        case .goatBot:
            let cleanParam: (String?) -> String? = { raw in
                guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
                    return nil
                }
                return trimmed
            }
            let botId = cleanParam(p["botId"]) ?? cleanParam(query["botId"]) ?? cleanParam(query["bot_id"])
            let envId = cleanParam(p["environmentId"])
                ?? cleanParam(query["rosterEnvironmentId"])
                ?? cleanParam(query["environmentId"])
                ?? cleanParam(query["environment_id"])
                ?? cleanParam(query["machineId"])
            return .goatBot(botId: botId, rosterEnvironmentId: envId)
        case .thread:
            // `new/draft` links are rebuilt by `GoatDeepLink` before matching, and it takes a thread's `?prompt=` off first.
            return ref().map { .thread(.existing($0)) }
        case .newTaskProject: return .newTaskProject(defaultMachine: query["defaultMachine"] == "1")
        case .newTaskEnvironment: return .newTaskEnvironment
        case .newTaskBranch: return .newTaskBranch
        case .addProject: return .addProject
        case .addProjectRepository: return .addProjectRepository(GoatRouteParams(query))
        case .addProjectDestination: return .addProjectDestination(GoatRouteParams(query))
        case .addProjectLocal: return .addProjectLocal(GoatRouteParams(query))
        case .addProjectNew: return .addProjectNew(GoatRouteParams(query))
        case .newTaskFiles: return .newTaskFiles
        case .newTaskFile: return p["path"].map { .newTaskFile(path: $0) }
        case .newTaskAttachment: return p["attachmentId"].map { .newTaskAttachment(attachmentId: $0) }
        case .newTaskThreadSettings: return .newTaskThreadSettings
        case .threadTerminal: return ref().map { .threadTerminal($0) }
        case .threadDevicePreview: return ref().map { .threadDevicePreview($0) }
        case .threadBrowserPreview: return ref().map { .threadBrowserPreview($0) }
        case .threadReview: return ref().map { .threadReview($0) }
        case .threadReviewComment: return ref().map { .threadReviewComment($0) }
        case .projectFiles:
            guard let context = filesContext(projectId: p["projectId"]), let projectId = context.projectId else { return nil }
            return .projectFiles(
                environmentId: context.environmentId, projectId: projectId, cwd: context.cwd, projectName: context.projectName
            )
        case .threadFiles: return filesContext().map { .threadFiles($0) }
        case .threadFile:
            guard let context = filesContext(), let path = p["path"] else { return nil }
            return .threadFile(context, path: path, line: GoatFilesContext.normalizedLine(query["line"]))
        case .threadMcpApp:
            guard let ref = ref(),
                  let itemId = p["itemId"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !itemId.isEmpty else { return nil }
            return .threadMcpApp(ref, itemId: itemId)
        case .threadAttachment:
            guard let ref = ref(), let attachmentId = p["attachmentId"] else { return nil }
            return .threadAttachment(ref, attachmentId: attachmentId)
        case .gitOverview: return ref().map { .gitOverview($0) }
        case .threadPullRequests: return ref().map { .threadPullRequests($0) }
        case .gitCommit: return ref().map { .gitCommit($0) }
        case .gitBranches: return ref().map { .gitBranches($0) }
        case .gitConfirm:
            return ref().map { .gitConfirm($0, confirmAction: query["confirmAction"].flatMap(GoatGitConfirmAction.init(rawValue:))) }
        case .settings: return .settings
        case .settingsEnvironmentDetail: return p["environmentId"].map { .settingsEnvironmentDetail(environmentId: $0) }
        case .settingsOpenSourceLicense: return p["entryKey"].map { .settingsOpenSourceLicense(entryKey: $0) }
        case .settingsLegal: return .settingsLegal
        case .connections: return .connections
        case .connectionsNew: return .connectionsNew(.pairingLink(query))
        case .pair: return .pair(.pairingLink(query))
        case .settingsEnvironmentNew: return GoatRoute.settingsPageRoute(match.name, .pairingLink(query))
        default:
            return GoatRoute.settingsPageRoute(match.name, GoatRouteParams(query))
        }
    }
}
