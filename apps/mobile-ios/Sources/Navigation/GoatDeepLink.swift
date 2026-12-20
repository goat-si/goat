import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What an app link opens, validated through Rust `parseDeepLinkUrl` / `DeepLinkRouterHandle` (`MIG-17`)
/// and extended RN route matching (`lib/appLinking.ts:47-206`).
public enum GoatDeepLink: Equatable, Sendable {
    case tab(WorkspaceTab)
    case settingsTab
    case settingsPage(GoatRoute)
    case detail(GoatRoute)
    case draft(GoatThreadDraft, then: GoatRoute?)
    case promptLink(Result<NewThreadLink, PromptLinkError>)
    case route(GoatRoute)

    public static func registeredSchemes(infoDictionary: [String: Any]?) -> Set<String> {
        let types = infoDictionary?["CFBundleURLTypes"] as? [[String: Any]] ?? []
        return Set(types.flatMap { ($0["CFBundleURLSchemes"] as? [String]) ?? [] }.map { $0.lowercased() })
    }

    public static let appSchemes: Set<String> = registeredSchemes(infoDictionary: Bundle.main.infoDictionary)

    public static func acceptsScheme(_ scheme: String, registered: Set<String> = appSchemes) -> Bool {
        registered.contains(scheme.lowercased())
    }

    public static func parse(_ url: URL) -> GoatDeepLink? {
        guard url.scheme != nil else { return nil }
        #if canImport(GoatClientCore)
        do {
            let parsed = try GoatClientCore.parseDeepLinkUrl(rawUrl: url.absoluteString)
            if let mapped = mapRustDeepLinkTarget(parsed.target, url: url) {
                return mapped
            }
        } catch let error as GoatClientCore.FfiCorePlatformError {
            if case .LinkBlocked(let reason, _) = error {
                switch reason {
                case .externalApprovalForbidden, .dangerousScheme, .unsafeCharacters, .pathTraversal, .untrustedHost:
                    return nil
                case .unsupportedScheme, .malformedTarget:
                    break
                }
            }
        } catch {}
        #endif
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        let host = components?.host ?? ""
        let path = components?.path ?? ""
        let rawPath = host.isEmpty ? path : host + path
        let trimmedPath = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
        let queryNames = Set((components?.queryItems ?? []).map(\.name))
        if trimmedPath == "new", !queryNames.isDisjoint(with: PromptLinksResolver.promptLinkParamKeys) {
            return .promptLink(PromptLinksResolver.parseNewThreadLink(query: components?.percentEncodedQuery ?? ""))
        }
        let query = Dictionary(
            (components?.queryItems ?? []).compactMap { item in item.value.map { (item.name, $0) } },
            uniquingKeysWith: { first, _ in first }
        )
        return parse(path: rawPath, query: query)
    }

    #if canImport(GoatClientCore)
    static func mapRustDeepLinkTarget(_ target: GoatClientCore.FfiDeepLinkTarget, url: URL? = nil) -> GoatDeepLink? {
        switch target {
        case .thread(let envID, let threadID, _):
            return .detail(.thread(.existing(GoatThreadRef(environmentId: envID, threadId: threadID))))
        case .bot(let envID, let botID, _):
            if botID == nil && envID == nil {
                // When a URL is present, let GoatLinkMatcher distinguish `goat2://bots` (.tab(.bots))
                // vs `goat2://bot` (.detail(.goatBot())) and preserve RN query params (botId/bot_id/rosterEnvironmentId).
                return url == nil ? .tab(.bots) : nil
            }
            return .detail(.goatBot(botId: botID, rosterEnvironmentId: envID))
        case .inbox(_, let filter):
            // Defer filtered inbox aliases like `goat2://decisions` (filter: "approvals") to GoatLinkMatcher.
            if url != nil, filter != nil { return nil }
            return .tab(.inbox)
        case .settings(let section):
            return section == nil ? .settingsTab : nil
        case .approval(_, _, _):
            return .tab(.inbox)
        case .pairing(_, _), .pullRequest(_, _, _, _):
            // Preserve full RN query/projectId params via GoatLinkMatcher when a URL is present.
            if url != nil { return nil }
            if case .pairing(let code, let relay) = target {
                var q: [String: String] = [:]
                if let code { q["code"] = code }
                if let relay { q["relay"] = relay }
                return .route(.pair(.pairingLink(q)))
            }
            return .tab(.threads)
        }
    }

    func toRustDeepLinkTarget() -> GoatClientCore.FfiDeepLinkTarget? {
        switch self {
        case .detail(.thread(.existing(let ref))):
            return .thread(environmentId: ref.environmentId, threadId: ref.threadId, messageId: nil)
        case .detail(.goatBot(let botID, let envID)):
            return .bot(environmentId: envID, botId: botID, taskId: nil)
        case .tab(.bots):
            return .bot(environmentId: nil, botId: nil, taskId: nil)
        case .tab(.inbox):
            return .inbox(environmentId: nil, filter: nil)
        case .settingsTab:
            return .settings(section: nil)
        default:
            return nil
        }
    }
    #endif

    /// Path form of `parse(_:)`, without scheme: e.g. `threads/env-1/thread-9`.
    public static func parse(path rawPath: String, query: [String: String] = [:]) -> GoatDeepLink? {
        let path = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard !path.isEmpty, !isFiltered(path) else { return nil }
        let segments = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)

        if segments.count == 1, let tab = WorkspaceTab(rawValue: segments[0].lowercased()) {
            return .tab(tab)
        }
        if segments.first?.lowercased() == "threads", segments.count >= 2,
           segments.count == 2 || segments[1].isEmpty || segments[2].isEmpty {
            return .tab(.threads)
        }
        if let head = segments.first?.lowercased(), (head == "bot" || head == "bots"), segments.count >= 2 {
            let hasEmptySegment = segments[1].isEmpty || (segments.count >= 3 && segments[2].isEmpty)
            if hasEmptySegment || (head == "bots" && segments.count == 2) {
                return .tab(.bots)
            }
        }
        if segments.count >= 2, segments[0] == "new", segments[1] == "draft" {
            return draftLink(segments: segments, query: query)
        }
        guard let match = GoatLinkMatcher.match(segments),
              let route = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        switch route.name {
        case .settings: return .settingsTab
        case .thread, .pullRequest, .goatBot: return .detail(route)
        default: return route.name.isSettingsPage ? .settingsPage(route) : .route(route)
        }
    }

    private static func isFiltered(_ path: String) -> Bool {
        let lower = path.lowercased()
        let first = lower.split(separator: "/").first.map(String.init) ?? ""
        if ["approve", "mesh-join", "web-login", "expo-development-client", "expo-sharing", "connect-onboarding"].contains(first) {
            return true
        }
        return lower == "oauth/callback" || lower == "oauth/connector-callback"
            || lower == "settings/auth" || lower == "settings/waitlist"
    }

    public static func fromNotificationUserInfo(_ userInfo: [AnyHashable: Any]) -> GoatDeepLink? {
        if isSilentNotificationDismiss(userInfo) { return nil }
        let payload = flattenedNotificationPayload(userInfo)
        let kind = (payload["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        if kind == SettingsTestNotification.kind { return nil }

        for urlKey in ["url", "deepLink", "deep_link", "link"] {
            if let rawURL = (payload[urlKey] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !rawURL.isEmpty {
                guard !isBlockedExternalApprovalDeepLink(rawURL),
                      let url = URL(string: rawURL),
                      let scheme = url.scheme?.lowercased(),
                      PairingLinkParser.acceptedPairLinkSchemes.contains(scheme) || acceptsScheme(scheme) else { return nil }
                return parse(url)
            }
        }

        let envID = firstNonEmptyString(in: payload, keys: ["environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id"]) ?? ""
        let botID = firstNonEmptyString(in: payload, keys: ["botId", "bot_id"])
        if kind == "bot_reply", let botID {
            return .detail(.goatBot(botId: botID, rosterEnvironmentId: envID.isEmpty ? nil : envID))
        }
        if let threadID = firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"]) {
            let scoped = envID.isEmpty ? threadID : HostScopedThreadID.format(environmentID: envID, threadID: threadID)
            let resolvedEnv = envID.isEmpty ? (HostScopedThreadID.environmentID(from: threadID) ?? "") : envID
            return .detail(.thread(.existing(GoatThreadRef(environmentId: resolvedEnv, threadId: scoped))))
        }
        if let botID {
            if !envID.isEmpty,
               let eEnv = envID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed),
               let eBot = botID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed),
               let parsed = parse(path: "bot/\(eEnv)/\(eBot)") {
                return parsed
            }
            return .detail(.goatBot(botId: botID, rosterEnvironmentId: envID.isEmpty ? nil : envID))
        }
        if kind == "needs_you" || firstNonEmptyString(in: payload, keys: ["requestId", "request_id"]) != nil {
            return .tab(.inbox)
        }
        return nil
    }

    public static func isSilentNotificationDismiss(_ userInfo: [AnyHashable: Any]) -> Bool {
        let payload = flattenedNotificationPayload(userInfo)
        let kind = ((payload["type"] as? String) ?? (payload["kind"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if ["dismiss", "notification_dismissed", "silent_dismiss"].contains(kind) { return true }
        let reason = (payload["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        return reason == "request_resolved" || reason == "thread_read"
    }

    public static func notificationDismissIdentifiers(
        from userInfo: [AnyHashable: Any]
    ) -> (threadID: String?, requestID: String?, badgeCount: Int?) {
        let payload = flattenedNotificationPayload(userInfo)
        let threadID = firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"])
        let requestID = firstNonEmptyString(in: payload, keys: ["requestId", "request_id"])
        let badge = (payload["badgeCount"] as? Int)
            ?? (payload["badge"] as? Int)
            ?? ((userInfo["aps"] as? [AnyHashable: Any])?["badge"] as? Int)
        return (threadID, requestID, badge.map { max(0, $0) })
    }

    private static func flattenedNotificationPayload(_ userInfo: [AnyHashable: Any]) -> [String: Any] {
        var out: [String: Any] = [:]
        for containerKey in ["data", "goat"] {
            if let nested = userInfo[containerKey] as? [AnyHashable: Any] {
                for (k, v) in nested { if let key = k as? String { out[key] = v } }
            }
        }
        for (k, v) in userInfo { if let key = k as? String, key != "aps" { out[key] = v } }
        return out
    }

    private static func firstNonEmptyString(in dict: [String: Any], keys: [String]) -> String? {
        for key in keys {
            if let raw = (dict[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty { return raw }
        }
        return nil
    }

    private static func draftLink(segments: [String], query: [String: String]) -> GoatDeepLink? {
        var extras = query
        for key in ["branch", "worktreePath", "environmentId", "projectId", "requestId", "defaultMachine"] { extras[key] = nil }
        let draft = GoatThreadDraft(
            requestId: query["requestId"] ?? UUID().uuidString,
            environmentId: query["environmentId"], projectId: query["projectId"],
            defaultMachine: query["defaultMachine"] == "1", extras: extras
        )
        guard segments.count > 2 else { return .draft(draft, then: nil) }
        guard let match = GoatLinkMatcher.match(segments), match.name != .thread,
              let screen = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        return .draft(draft, then: screen)
    }
}

extension GoatNavigator {
    @discardableResult
    public func open(_ link: GoatDeepLink) -> Bool {
        if deliverPairingLink(link) { return true }
        switch link {
        case .tab(let tab):
            presentations = []
            showTab(tab, force: true)
            path = []
            return true
        case .settingsTab:
            presentations = []
            return showSettingsTab(force: true)
        case .settingsPage(let page): return openSettings(page)
        case .detail(let route): return selectDetail(route)
        case .draft(let draft, let screen):
            guard selectDetail(.thread(.draft(draft))) else { return false }
            return screen.map { navigate($0) } ?? true
        case .promptLink(let link): return openPromptLink(link)
        case .route(let route): return navigate(route)
        }
    }

    @discardableResult
    public func open(url: URL) -> Bool {
        guard let scheme = url.scheme, GoatDeepLink.acceptsScheme(scheme, registered: linkSchemes),
              let link = GoatDeepLink.parse(url) else { return false }
        return open(link)
    }
}
