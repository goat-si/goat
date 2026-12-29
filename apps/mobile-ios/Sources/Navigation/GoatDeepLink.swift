import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What an app link opens, validated through Rust `parseDeepLinkUrl` / `DeepLinkRouterHandle` (`MIG-17`),
/// `normalize_push_payload_json` (`R-19D`), and extended RN route matching (`lib/appLinking.ts:47-206`).
public enum GoatDeepLink: Equatable, Sendable {
    case tab(WorkspaceTab)
    case settingsTab
    case settingsPage(GoatRoute)
    case detail(GoatRoute)
    case draft(GoatThreadDraft, then: GoatRoute?)
    /// A thread link's `?prompt=`: the thread to open and the text for its composer, or why the text was dropped.
    case threadPrompt(GoatThreadRef, Result<LinkedPrompt, PromptLinkError>)
    case promptLink(Result<NewThreadLink, PromptLinkError>)
    case shareHandoff(id: String?)
    case route(GoatRoute)

    /// Official GOAT 2 Universal Link (`applinks:`) hosts allowed for `https://` deep links (`U-P0-11`).
    public static let universalLinkAllowedHosts: Set<String> = [
        "app.trygoat.ai",
        "nightly.app.trygoat.ai",
        "goat.si",
        "www.goat.si",
        "app.goat.si",
    ]

    public static func registeredSchemes(infoDictionary: [String: Any]?) -> Set<String> {
        Set(((infoDictionary?["CFBundleURLTypes"] as? [[String: Any]]) ?? []).flatMap { ($0["CFBundleURLSchemes"] as? [String]) ?? [] }.map { $0.lowercased() })
    }

    public static let appSchemes: Set<String> = registeredSchemes(infoDictionary: Bundle.main.infoDictionary)

    public static func acceptsScheme(_ scheme: String, registered: Set<String> = appSchemes) -> Bool {
        registered.contains(scheme.lowercased())
    }

    public static func parse(_ url: URL) -> GoatDeepLink? {
        guard let scheme = url.scheme?.lowercased(), !scheme.isEmpty else { return nil }
        if scheme == "https" || scheme == "http" {
            return parseUniversalLink(url)
        }
        return carryingThreadPrompt(url, parse: parseAppSchemeLink)
    }

    private static func parseAppSchemeLink(_ url: URL) -> GoatDeepLink? {
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        let host = components?.host ?? "", path = components?.path ?? ""
        let hasEmptyPathSegment = path.contains("//")
        #if canImport(GoatClientCore)
        do {
            let parsed = try GoatClientCore.parseDeepLinkUrl(rawUrl: urlForCoreCheck(url).absoluteString)
            // The Rust parser drops a thread link's `?machine=`, which the path form reads.
            if !hasEmptyPathSegment, !namesMachine(url), let mapped = mapRustDeepLinkTarget(parsed.target, url: url) { return mapped }
        } catch let error as GoatClientCore.FfiCorePlatformError {
            if case .LinkBlocked(let reason, _) = error {
                switch reason {
                case .externalApprovalForbidden, .dangerousScheme, .unsafeCharacters, .pathTraversal, .untrustedHost: return nil
                case .unsupportedScheme, .malformedTarget: break
                }
            }
        } catch {}
        #endif
        let rawPath = host.isEmpty ? path : host + path
        let trimmedPath = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
        if trimmedPath == "new", !Set((components?.queryItems ?? []).map(\.name)).isDisjoint(with: PromptLinksResolver.promptLinkParamKeys) {
            return .promptLink(PromptLinksResolver.parseNewThreadLink(query: components?.percentEncodedQuery ?? ""))
        }
        let query = Dictionary((components?.queryItems ?? []).compactMap { item in item.value.map { (item.name, $0) } }, uniquingKeysWith: { first, _ in first })
        // Segments are split before they are decoded, so `%2F` stays inside its segment.
        return parse(path: host + (components?.percentEncodedPath ?? ""), query: query)
    }

    /// The Rust parser refuses every encoded slash as a climb out of its segment. A GitLab repository in a pull request link
    /// (`group%2Fapp`) and a note in a folder need them, so that one segment is checked here and Rust checks the link without its
    /// slashes. A computer name this app cannot use is left out as well: such a link opens the Threads tab. Rust still sees and
    /// refuses one with a control character.
    static func urlForCoreCheck(_ url: URL) -> URL {
        guard var components = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return url }
        var segments = components.percentEncodedPath.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        let index: Int
        switch components.host?.lowercased() {
        case "threads":
            let items = components.percentEncodedQueryItems ?? []
            let usable = items.filter { item in
                guard item.name == "machine", let name = item.value?.removingPercentEncoding, !containsControlChar(name) else { return true }
                return machineName(name) != nil
            }
            guard usable.count < items.count else { return url }
            components.percentEncodedQueryItems = usable.isEmpty ? nil : usable
            return components.url ?? url
        case "pull-requests" where segments.count == 5: index = 3
        case "notes" where segments.count == 3: index = 2
        default: return url
        }
        guard let place = segments[index].removingPercentEncoding, place.contains("/"),
              !place.split(separator: "/", omittingEmptySubsequences: false).contains(where: { ["", ".", ".."].contains($0) })
        else { return url }
        segments[index] = segments[index].replacingOccurrences(of: "%2F", with: "-", options: .caseInsensitive)
        components.percentEncodedPath = segments.joined(separator: "/")
        return components.url ?? url
    }

    /// Whether a thread link says which computer it is on. The computer may go by another id than the app's.
    public static func namesMachine(_ url: URL) -> Bool {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return false }
        let isWeb = ["https", "http"].contains(components.scheme?.lowercased() ?? "")
        let path = (isWeb ? "" : components.host ?? "") + components.percentEncodedPath
        guard path.split(separator: "/").first?.lowercased() == "threads" else { return false }
        return components.queryItems?.first { $0.name == "machine" }.flatMap { machineName($0.value) } != nil
    }

    private static func machineName(_ raw: String?) -> String? {
        guard let name = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty, !containsControlChar(name),
              name != ".", name != "..", !name.contains(where: { $0 == "/" || $0 == "\\" || $0.isWhitespace }) else { return nil }
        return name
    }

    /// A copied thread link: `threads/<id>?machine=<machine>`. When the path names an environment too, the machine wins (Web
    /// `parseThreadAppLinkHref`).
    private static func machineThreadLink(_ segments: [String], query: [String: String]) -> GoatDeepLink? {
        guard segments.first?.lowercased() == "threads", segments.count == 2 || segments.count == 3, !segments.contains(""),
              let machine = machineName(query["machine"]), let id = segments[segments.count - 1].removingPercentEncoding,
              !id.isEmpty, !id.contains("/"), !containsControlChar(id) else { return nil }
        return .detail(.thread(.existing(GoatThreadRef(environmentId: machine, threadId: id))))
    }

    /// Parses an `https://` Universal Link strictly against `allowedHosts`, failing closed on HTTP,
    /// untrusted hosts, embedded credentials, non-standard ports, path traversal, blocked approval routes,
    /// and local-only `share-handoff` routes (`U-P0-11`).
    public static func parseUniversalLink(
        _ url: URL,
        allowedHosts: Set<String> = universalLinkAllowedHosts
    ) -> GoatDeepLink? {
        carryingThreadPrompt(url) { parseUniversalLinkWithoutThreadPrompt($0, allowedHosts: allowedHosts) }
    }

    /// A thread link's `?prompt=` is free text that may hold encoded newlines, so it leaves the URL before the strict
    /// link checks run and is bounded and cleaned on its own, as Rust `links/prompt.rs` and RN `useThreadPromptLink` do.
    private static func carryingThreadPrompt(_ url: URL, parse: (URL) -> GoatDeepLink?) -> GoatDeepLink? {
        guard var components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let query = components.percentEncodedQuery else { return parse(url) }
        let pairs = query.split(separator: "&", omittingEmptySubsequences: false)
        let kept = pairs.filter { !SearchParams(String($0)).contains("prompt") }
        guard kept.count < pairs.count else { return parse(url) }
        components.percentEncodedQuery = kept.isEmpty ? nil : kept.joined(separator: "&")
        guard let bare = components.url, let link = parse(bare),
              case .detail(.thread(.existing(let ref))) = link else { return parse(url) }
        switch PromptLinksResolver.parseThreadLinkPrompt(query: query) {
        case .success(nil): return link
        case .success(let prompt?): return .threadPrompt(ref, .success(prompt))
        case .failure(let error): return .threadPrompt(ref, .failure(error))
        }
    }

    /// The computer, project, thread and bot of a web link are one segment each, as Rust requires of app links.
    private static func hasSlashInID(_ percentEncodedPath: String) -> Bool {
        let segments = percentEncodedPath.lowercased().split(separator: "/")
        guard let head = segments.first, ["threads", "bot", "bots", "pull-requests", "projects"].contains(head) else { return false }
        return segments.dropFirst().prefix(2).contains { $0.contains("%2f") || $0.contains("%5c") }
    }

    private static func parseUniversalLinkWithoutThreadPrompt(_ url: URL, allowedHosts: Set<String>) -> GoatDeepLink? {
        let rawAbsolute = url.absoluteString
        guard !containsControlChar(rawAbsolute),
              !isBlockedExternalApprovalDeepLink(rawAbsolute),
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.scheme?.lowercased() == "https",
              components.user == nil,
              components.password == nil,
              (components.port == nil || components.port == 443),
              let host = components.host?.lowercased(),
              !host.isEmpty,
              allowedHosts.contains(host)
        else {
            return nil
        }
        let rawPath = components.path
        guard !rawPath.isEmpty,
              !rawPath.contains("//"),
              !rawPath.contains("\\"),
              !containsControlChar(rawPath)
        else {
            return nil
        }
        let decodedPath = rawPath.removingPercentEncoding ?? rawPath
        let doubleDecodedPath = decodedPath.removingPercentEncoding ?? decodedPath
        guard !containsControlChar(decodedPath), !containsControlChar(doubleDecodedPath) else {
            return nil
        }
        let hasTraversal = [rawPath, decodedPath, doubleDecodedPath].contains { candidate in
            candidate.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains("..")
        }
        guard !hasTraversal, !hasSlashInID(components.percentEncodedPath) else { return nil }
        for item in components.queryItems ?? [] {
            let decodedName = item.name.removingPercentEncoding ?? item.name
            if containsControlChar(item.name) || containsControlChar(decodedName) {
                return nil
            }
            if let value = item.value {
                let decodedValue = value.removingPercentEncoding ?? value
                if containsControlChar(value) || containsControlChar(decodedValue) {
                    return nil
                }
            }
        }
        let trimmedPath = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard !trimmedPath.isEmpty else { return nil }
        let loweredPath = trimmedPath.lowercased()
        // Local Share Extension handoff is strictly custom-scheme only, never external web Universal Links.
        if loweredPath == "share-handoff" || loweredPath.hasPrefix("share-handoff/") {
            return nil
        }
        if loweredPath == "new",
           !Set((components.queryItems ?? []).map(\.name)).isDisjoint(with: PromptLinksResolver.promptLinkParamKeys)
        {
            return .promptLink(PromptLinksResolver.parseNewThreadLink(query: components.percentEncodedQuery ?? ""))
        }
        let query = Dictionary(
            (components.queryItems ?? []).compactMap { item in item.value.map { (item.name, $0) } },
            uniquingKeysWith: { first, _ in first }
        )
        return parse(path: components.percentEncodedPath, query: query)
    }

    #if canImport(GoatClientCore)
    static func mapRustDeepLinkTarget(_ target: GoatClientCore.FfiDeepLinkTarget, url: URL? = nil) -> GoatDeepLink? {
        switch target {
        case .thread(let envID, let threadID, _): .detail(.thread(.existing(GoatThreadRef(environmentId: envID, threadId: threadID))))
        case .bot(let envID, let botID, _): (botID == nil && envID == nil) ? (url == nil ? .tab(.bots) : nil) : .detail(.goatBot(botId: botID, rosterEnvironmentId: envID))
        case .inbox(_, let filter): (url != nil && filter != nil) ? nil : .tab(.inbox)
        case .settings(let section): section == nil ? .settingsTab : nil
        case .approval: .tab(.inbox)
        case .pairing(let code, let relay):
            url != nil ? nil : .route(.pair(.pairingLink(["code": code, "relay": relay].compactMapValues { $0 })))
        case .pullRequest: url == nil ? .tab(.threads) : nil
        }
    }

    func toRustDeepLinkTarget() -> GoatClientCore.FfiDeepLinkTarget? {
        switch self {
        case .detail(.thread(.existing(let ref))): .thread(environmentId: ref.environmentId, threadId: ref.threadId, messageId: nil)
        case .detail(.goatBot(let botID, let envID)): .bot(environmentId: envID, botId: botID, taskId: nil)
        case .tab(.bots): .bot(environmentId: nil, botId: nil, taskId: nil)
        case .tab(.inbox): .inbox(environmentId: nil, filter: nil)
        case .settingsTab: .settings(section: nil)
        default: nil
        }
    }
    #endif

    /// Path form of `parse(_:)`, without scheme: e.g. `threads/env-1/thread-9`.
    public static func parse(path rawPath: String, query: [String: String] = [:]) -> GoatDeepLink? {
        let path = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard !path.isEmpty, !isFiltered(path) else { return nil }
        let segments = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        if segments.count == 1, segments[0].lowercased() == "share-handoff" {
            if let rawID = query["id"]?.trimmingCharacters(in: .whitespacesAndNewlines), !rawID.isEmpty {
                guard let validID = IncomingShareDraftRouter.validateShareHandoffID(rawID) else { return nil }
                return .shareHandoff(id: validID)
            }
            return .shareHandoff(id: nil)
        }
        if segments.count == 1, let tab = WorkspaceTab(rawValue: segments[0].lowercased()) { return .tab(tab) }
        if let link = machineThreadLink(segments, query: query) { return link }
        if segments.first?.lowercased() == "threads", segments.count >= 2, segments.count == 2 || segments[1].isEmpty || segments[2].isEmpty { return .tab(.threads) }
        if let head = segments.first?.lowercased(), head == "bot" || head == "bots", segments.count >= 2,
           segments[1].isEmpty || (segments.count >= 3 && segments[2].isEmpty) || (head == "bots" && segments.count == 2) { return .tab(.bots) }
        if segments.count >= 2, segments[0] == "new", segments[1] == "draft" { return draftLink(segments: segments, query: query) }
        guard let match = GoatLinkMatcher.match(segments), let route = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        switch route.name {
        case .settings: return .settingsTab
        case .thread, .pullRequest, .goatBot: return .detail(route)
        default: return route.name.isSettingsPage ? .settingsPage(route) : .route(route)
        }
    }

    private static func isFiltered(_ path: String) -> Bool {
        let lower = path.lowercased(), first = lower.split(separator: "/").first.map(String.init) ?? ""
        return ["approve", "mesh-join", "web-login", "expo-development-client", "expo-sharing", "connect-onboarding"].contains(first)
            || ["oauth/callback", "oauth/connector-callback", "settings/auth", "settings/waitlist"].contains(lower)
    }

    // MARK: - R-19D Canonical APNs Push Payload Normalization

    private static let prKinds: Set<String> = ["pr", "pull_request", "pull-request", "pull_requests", "pr_update", "pr_review", "pr_comment", "pr_checks", "pr_merged"]
    private static let decisionKinds: Set<String> = ["decision", "decisions", "decision_request", "approval", "approval_request", "needs_approval"]
    private static let handoffKinds: Set<String> = ["handoff", "human_handoff", "handoff_request", "needs_handoff", "secret_handoff"]
    private static let artifactKinds: Set<String> = ["artifact", "artifact_ready", "artifact_updated", "artifact_created"]
    private static let botKinds: Set<String> = ["bot_reply", "goat-bot-attention", "bot"]

    private enum NormalizedPushRoute {
        case thread(env: String?, threadID: String)
        case bot(env: String?, botID: String?, threadID: String?)
        case decision(env: String?, decisionID: String?, requestID: String?, threadID: String?)
        case handoff(env: String?, threadID: String?)
        case pullRequest(env: String?, repo: String?, number: Int?, host: String?, threadID: String?)
        case artifact(env: String?, artifactID: String?, threadID: String?)
        case inbox(filter: String?)
        case pairing(code: String?, relay: String?)
        case settings
        case silentDismiss
        case ignore(env: String?, reason: String)
    }

    private struct NormalizedPushResult {
        let threadID: String?; let requestID: String?; let badgeCount: Int?; let route: NormalizedPushRoute
    }

    private static func isExplicitSilentDismiss(_ payload: [String: Any]) -> Bool {
        let kind = ((payload["type"] as? String) ?? (payload["kind"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if ["dismiss", "notification_dismissed", "silent_dismiss"].contains(kind) { return true }
        let reason = (payload["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        return reason == "request_resolved" || reason == "thread_read"
    }

    public static func fromNotificationUserInfo(_ userInfo: [AnyHashable: Any]) -> GoatDeepLink? {
        let payload = flattenedNotificationPayload(userInfo)
        if isExplicitSilentDismiss(payload) { return nil }
        let rawKind = (firstNonEmptyString(in: payload, keys: ["kind", "type", "category"]) ?? "").lowercased()
        if rawKind == SettingsTestNotification.kind { return nil }
        if let rawURL = firstNonEmptyString(in: payload, keys: ["url", "deepLink", "deep_link", "link"]) {
            guard !isBlockedExternalApprovalDeepLink(rawURL),
                  let url = URL(string: rawURL), let scheme = url.scheme?.lowercased(),
                  PairingLinkParser.acceptedPairLinkSchemes.contains(scheme) || acceptsScheme(scheme) else { return nil }
            return parse(url)
        }
        guard let normalized = normalizePushPayload(userInfo, payload: payload, rawKind: rawKind, forRouteResolution: true) else {
            return nil
        }
        return mapNormalizedPushRoute(normalized.route, rawKind: rawKind, payload: payload)
    }

    public static func isSilentNotificationDismiss(_ userInfo: [AnyHashable: Any]) -> Bool {
        let payload = flattenedNotificationPayload(userInfo)
        if isExplicitSilentDismiss(payload) { return true }
        guard let norm = normalizePushPayload(userInfo, payload: payload, rawKind: "", forRouteResolution: false) else { return false }
        if case .silentDismiss = norm.route { return true }
        return false
    }

    public static func notificationDismissIdentifiers(from userInfo: [AnyHashable: Any]) -> (threadID: String?, requestID: String?, badgeCount: Int?) {
        let payload = flattenedNotificationPayload(userInfo)
        let rawBadge = ((payload["badgeCount"] as? Int) ?? (payload["badge_count"] as? Int) ?? (payload["badge"] as? Int)
            ?? ((userInfo["aps"] as? [AnyHashable: Any])?["badge"] as? Int)).map { max(0, $0) }
        if let norm = normalizePushPayload(userInfo, payload: payload, rawKind: "", forRouteResolution: false) {
            return (norm.threadID, norm.requestID, norm.badgeCount ?? rawBadge)
        }
        return (firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"]), firstNonEmptyString(in: payload, keys: ["requestId", "request_id"]), rawBadge)
    }

    private static func mapNormalizedPushRoute(_ route: NormalizedPushRoute, rawKind: String, payload: [String: Any]) -> GoatDeepLink? {
        func scopedRef(env: String?, threadID: String) -> GoatThreadRef {
            let e = env ?? ""
            return GoatThreadRef(environmentId: e.isEmpty ? (HostScopedThreadID.environmentID(from: threadID) ?? "") : e, threadId: e.isEmpty ? threadID : HostScopedThreadID.format(environmentID: e, threadID: threadID))
        }
        switch route {
        case .silentDismiss: return nil
        case .ignore(let env, let reason):
            return (reason == "no_routable_target" && env?.isEmpty == false) ? .settingsPage(.settingsEnvironmentDetail(environmentId: env!)) : nil
        case .bot(let env, let botID, let threadID):
            // A bot can have several chats. The thread says which one, and opens in Bot Chat (GoatNavigator+BotChat.swift).
            if let threadID { return .detail(.thread(.existing(scopedRef(env: env, threadID: threadID)))) }
            if !botKinds.contains(rawKind), let botID, let env, !env.isEmpty,
               let eEnv = env.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed),
               let eBot = botID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed),
               let parsed = parse(path: "bot/\(eEnv)/\(eBot)") { return parsed }
            return .detail(.goatBot(botId: botID, rosterEnvironmentId: env?.isEmpty == true ? nil : env))
        case .artifact(let env, let artifactID, let threadID):
            if let artifactID, let env, !env.isEmpty {
                var params = ["environmentId": env, "artifactId": artifactID]
                if let label = firstNonEmptyString(in: payload, keys: ["machineLabel", "machine_label", "machineName", "machine_name"]), !containsControlChar(label) { params["machineLabel"] = label }
                if let v = firstPositiveInt(in: payload, keys: ["version", "artifactVersion", "artifact_version"]) { params["version"] = String(v) }
                if (payload["showActions"] as? Bool) == true || (payload["showActions"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "true" { params["showActions"] = "true" }
                return .route(.artifactViewer(GoatRouteParams(params)))
            }
            return threadID.map { .detail(.thread(.existing(scopedRef(env: env, threadID: $0)))) } ?? .tab(.library)
        case .pullRequest(let env, let repo, let number, let host, let threadID):
            if let env, !env.isEmpty, let projectID = safeNotificationID(in: payload, keys: ["projectId", "project_id"]), let repo, let number {
                return .detail(.pullRequest(
                    environmentId: env, projectId: projectID, repository: repo, number: number,
                    host: host ?? safeNotificationID(in: payload, keys: ["host", "prHost", "pr_host"]),
                    threadId: threadID.map { scopedRef(env: env, threadID: $0).threadId },
                    navigationUrl: safeExternalHTTPURL(in: payload, keys: ["navigationUrl", "navigation_url", "prUrl", "pr_url"])
                ))
            }
            return threadID.map { .route(.threadPullRequests(scopedRef(env: env, threadID: $0))) } ?? .route(.pullRequests)
        case .decision(let env, let decisionID, let requestID, let threadID):
            // Any needs_you / decision / approval push that names its thread opens that thread directly
            // (matching Android GoatDeepLink.kt and SealedPushTests).
            if let threadID { return .detail(.thread(.existing(scopedRef(env: env, threadID: threadID)))) }
            return (decisionID != nil || requestID != nil || decisionKinds.contains(rawKind)) ? .route(.decisions) : .tab(.inbox)
        case .handoff(let env, let threadID):
            return threadID.map { .detail(.thread(.existing(scopedRef(env: env, threadID: $0)))) } ?? .route(.decisions)
        case .thread(let env, let threadID): return .detail(.thread(.existing(scopedRef(env: env, threadID: threadID))))
        case .inbox(let filter): return filter == "artifacts" ? .tab(.library) : .tab(.inbox)
        case .pairing(let code, let relay): return .route(.pair(.pairingLink(["code": code, "relay": relay].compactMapValues { $0 })))
        case .settings: return .settingsTab
        }
    }

    private static func normalizePushPayload(
        _ userInfo: [AnyHashable: Any], payload: [String: Any], rawKind: String, forRouteResolution: Bool
    ) -> NormalizedPushResult? {
        #if canImport(GoatClientCore)
        guard let json = encodeSanitizedNotificationJSON(userInfo, payload: payload, rawKind: rawKind, forRouteResolution: forRouteResolution),
              let n = try? GoatClientCore.normalizePushPayloadJson(platform: .apns, payloadJson: json) else { return nil }
        let route: NormalizedPushRoute = switch n.route {
        case .thread(let e, let m, let t, _): .thread(env: e ?? m, threadID: t)
        case .bot(let e, let m, let b, let t): .bot(env: e ?? m, botID: b, threadID: t)
        case .decision(let e, let m, let d, let req, let t): .decision(env: e ?? m, decisionID: d, requestID: req, threadID: t)
        case .handoff(let e, let m, _, let t): .handoff(env: e ?? m, threadID: t)
        case .pullRequest(let e, let m, let r, let num, let h, let t): .pullRequest(env: e ?? m, repo: r, number: num.flatMap(Int.init(exactly:)), host: h, threadID: t)
        case .artifact(let e, let m, let a, let t): .artifact(env: e ?? m, artifactID: a, threadID: t)
        case .inbox(_, _, let f): .inbox(filter: f)
        case .pairing(let c, let r): .pairing(code: c, relay: r)
        case .settings: .settings
        case .silentDismiss: .silentDismiss
        case .ignore(let reason): .ignore(env: n.environmentId ?? n.machineId, reason: reason)
        }
        return NormalizedPushResult(threadID: n.threadId, requestID: n.requestId, badgeCount: n.badgeCount.map(Int.init), route: route)
        #else
        let kind = rawKind.isEmpty ? (firstNonEmptyString(in: payload, keys: ["type", "kind", "category"]) ?? "").lowercased() : rawKind
        let badge = ((payload["badgeCount"] as? Int) ?? (payload["badge_count"] as? Int) ?? (payload["badge"] as? Int) ?? ((userInfo["aps"] as? [AnyHashable: Any])?["badge"] as? Int)).map { max(0, $0) }
        let rawTID = firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"]), rawReqID = firstNonEmptyString(in: payload, keys: ["requestId", "request_id"])
        if isExplicitSilentDismiss(payload) {
            return NormalizedPushResult(threadID: rawTID, requestID: rawReqID, badgeCount: badge, route: .silentDismiss)
        }
        _ = forRouteResolution
        let env = safeNotificationID(in: payload, keys: ["environmentId", "environment_id", "rosterEnvironmentId", "roster_environment_id", "machineId", "machine_id", "nodeId", "node_id"])
        let tid = safeNotificationID(in: payload, keys: ["threadId", "thread_id"]), bid = safeNotificationID(in: payload, keys: ["botId", "bot_id"])
        let artID = safeNotificationID(in: payload, keys: ["artifactId", "artifact_id"])
        let isPR = prKinds.contains(kind)
        let prNum = firstPositiveInt(in: payload, keys: isPR ? ["prNumber", "pr_number", "pullRequestNumber", "pull_request_number", "number"] : ["prNumber", "pr_number", "pullRequestNumber", "pull_request_number"])
        let route: NormalizedPushRoute
        if botKinds.contains(kind) { route = .bot(env: env, botID: bid, threadID: tid) }
        else if artifactKinds.contains(kind) || artID != nil { route = .artifact(env: env, artifactID: artID, threadID: tid) }
        else if isPR || prNum != nil { route = .pullRequest(env: env, repo: safeNotificationID(in: payload, keys: ["repository", "repo", "prRepository", "pr_repository"]), number: prNum, host: safeNotificationID(in: payload, keys: ["host", "prHost", "pr_host"]), threadID: tid) }
        else if decisionKinds.contains(kind) || kind == "needs_you" || safeNotificationID(in: payload, keys: ["decisionId", "decision_id"]) != nil || safeNotificationID(in: payload, keys: ["requestId", "request_id"]) != nil {
            route = .decision(env: env, decisionID: safeNotificationID(in: payload, keys: ["decisionId", "decision_id"]), requestID: safeNotificationID(in: payload, keys: ["requestId", "request_id"]), threadID: tid)
        }
        else if handoffKinds.contains(kind) || safeNotificationID(in: payload, keys: ["handoffId", "handoff_id"]) != nil { route = .handoff(env: env, threadID: tid) }
        else if let tid { route = .thread(env: env, threadID: tid) }
        else if bid != nil { route = .bot(env: env, botID: bid, threadID: nil) }
        else { route = .ignore(env: env, reason: "no_routable_target") }
        return NormalizedPushResult(threadID: rawTID, requestID: rawReqID, badgeCount: badge, route: route)
        #endif
    }

    #if canImport(GoatClientCore)
    private static func encodeSanitizedNotificationJSON(
        _ userInfo: [AnyHashable: Any], payload: [String: Any], rawKind: String, forRouteResolution: Bool
    ) -> String? {
        func clean(_ v: Any) -> Any? {
            if let s = v as? String { return s }; if let n = v as? NSNumber { return n }; if let u = v as? URL { return u.absoluteString }
            if let d = v as? [AnyHashable: Any] { return Dictionary(uniqueKeysWithValues: d.compactMap { k, val in (k as? String).flatMap { ks in clean(val).map { (ks, $0) } } }) }
            return (v as? [Any])?.compactMap(clean)
        }
        func clampBadges(in dict: inout [String: Any]) {
            for k in ["badgeCount", "badge_count", "badge"] {
                if let n = dict[k] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), n.int64Value < 0 { dict[k] = 0 }
                else if let s = (dict[k] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), let v = Int64(s), v < 0 { dict[k] = 0 }
            }
        }
        guard var root = clean(userInfo) as? [String: Any] else { return nil }
        for k in ["data", "goat"] {
            if let s = root[k] as? String, s.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("{"),
               let parsed = LiveGoatCoreClientProjections.parseJSONObject(s) { root[k] = parsed }
        }
        clampBadges(in: &root)
        for k in ["data", "goat", "aps"] { if var sub = root[k] as? [String: Any] { clampBadges(in: &sub); root[k] = sub } }

        if forRouteResolution {
            root.removeValue(forKey: "aps")
            let hasExplicitPRNum = firstPositiveInt(in: payload, keys: ["prNumber", "pr_number", "pullRequestNumber", "pull_request_number"]) != nil
            let isPR = prKinds.contains(rawKind) || (hasExplicitPRNum && !botKinds.contains(rawKind) && !artifactKinds.contains(rawKind) && !handoffKinds.contains(rawKind))
            if isPR { root["kind"] = "pr" }
            else if decisionKinds.contains(rawKind) { root["kind"] = "decision" }
            else if handoffKinds.contains(rawKind) { root["kind"] = "handoff" }
            else if artifactKinds.contains(rawKind) { root["kind"] = "artifact" }

            if isPR, root["repository"] == nil, root["repo"] == nil,
               let prRepo = firstNonEmptyString(in: payload, keys: ["prRepository", "pr_repository"]) {
                root["repository"] = prRepo
            }
            let dropReqID = botKinds.contains(rawKind)
                || (!decisionKinds.contains(rawKind) && rawKind != "needs_you"
                    && firstNonEmptyString(in: payload, keys: ["decisionId", "decision_id"]) == nil
                    && firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"]) != nil)
            func stripKeys(in dict: inout [String: Any]) {
                if !isPR { for k in ["number", "repository", "repo", "prRepo", "pr_repo", "prRepository", "pr_repository"] { dict.removeValue(forKey: k) } }
                if dropReqID { for k in ["requestId", "request_id"] { dict.removeValue(forKey: k) } }
            }
            stripKeys(in: &root)
            for k in ["data", "goat"] { if var sub = root[k] as? [String: Any] { stripKeys(in: &sub); root[k] = sub } }
        }
        guard JSONSerialization.isValidJSONObject(root), let data = try? JSONSerialization.data(withJSONObject: root) else { return nil }
        return String(data: data, encoding: .utf8)
    }
    #endif

    private static func containsControlChar(_ text: String) -> Bool {
        text.unicodeScalars.contains { $0.value <= 0x1F || $0.value == 0x7F || ($0.value >= 0x80 && $0.value <= 0x9F) || $0.value == 0x2028 || $0.value == 0x2029 }
    }

    private static func safeNotificationID(in dict: [String: Any], keys: [String]) -> String? {
        guard let raw = firstNonEmptyString(in: dict, keys: keys), raw.utf8.count <= 256, !containsControlChar(raw) else { return nil }
        let candidates = [raw] + ((raw.removingPercentEncoding.flatMap { $0 != raw ? [$0] : nil }) ?? [])
        guard !candidates.contains(where: { $0.components(separatedBy: "::").contains { $0.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains("..") } }) else { return nil }
        return raw
    }

    private static func safeExternalHTTPURL(in dict: [String: Any], keys: [String]) -> String? {
        guard let raw = firstNonEmptyString(in: dict, keys: keys), !containsControlChar(raw),
              let url = URL(string: raw), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http",
              let host = url.host, !host.isEmpty else { return nil }
        return raw
    }

    private static func firstPositiveInt(in dict: [String: Any], keys: [String]) -> Int? {
        for key in keys {
            guard let raw = dict[key] else { continue }
            if let v = raw as? Int, v > 0 { return v }
            if let v = raw as? Int64, v > 0, v <= Int64(Int.max) { return Int(v) }
            if let n = raw as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), n.intValue > 0, Double(n.intValue) == n.doubleValue { return n.intValue }
            if let s = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), let v = Int(s), v > 0 { return v }
        }
        return nil
    }

    private static func flattenedNotificationPayload(_ userInfo: [AnyHashable: Any]) -> [String: Any] {
        var out: [String: Any] = [:]
        for c in ["data", "goat"] { if let nested = userInfo[c] as? [AnyHashable: Any] { for (k, v) in nested { if let key = k as? String { out[key] = v } } } }
        for (k, v) in userInfo { if let key = k as? String, key != "aps" { out[key] = v } }
        return out
    }

    private static func firstNonEmptyString(in dict: [String: Any], keys: [String]) -> String? {
        for key in keys { if let raw = (dict[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty { return raw } }
        return nil
    }

    private static func draftLink(segments: [String], query: [String: String]) -> GoatDeepLink? {
        var extras = query
        for key in ["branch", "worktreePath", "environmentId", "projectId", "requestId", "defaultMachine"] { extras[key] = nil }
        let draft = GoatThreadDraft(requestId: query["requestId"] ?? UUID().uuidString, environmentId: query["environmentId"], projectId: query["projectId"], defaultMachine: query["defaultMachine"] == "1", extras: extras)
        guard segments.count > 2 else { return .draft(draft, then: nil) }
        guard let match = GoatLinkMatcher.match(segments), match.name != .thread, let screen = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        return .draft(draft, then: screen)
    }
}

extension GoatNavigator {
    /// A thread link's `prompt` fills the opened thread's empty composer draft and is never sent. A draft the person
    /// already typed stays.
    @discardableResult
    public func open(_ link: GoatDeepLink, draftStore: ComposerDraftStore? = nil) -> Bool {
        if deliverPairingLink(link) { return true }
        switch link {
        case .tab(let tab): presentations = []; showTab(tab, force: true); path = []; return true
        case .settingsTab: presentations = []; return showSettingsTab(force: true)
        case .settingsPage(let page): return openSettings(page)
        case .detail(let route): return selectDetail(route)
        case .threadPrompt(let ref, let prompt):
            guard selectDetail(.thread(.existing(ref))) else { return false }
            if case .goatBot? = path.first {
                BotChatTabSelectionStore.shared.attach(prompt: prompt, for: ref)
                return true
            }
            (draftStore ?? .live).applyLinkedPrompt(
                prompt, for: ComposerDraftStore.key(environmentID: ref.environmentId, threadID: ref.threadId)
            )
            return true
        case .draft(let draft, let screen): guard selectDetail(.thread(.draft(draft))) else { return false }; return screen.map { navigate($0) } ?? true
        case .promptLink(let link): return openPromptLink(link)
        case .shareHandoff(let id):
            PendingIncomingShareHandoffStore.shared.record(handoffID: id)
            return true
        case .route(let route): return navigate(route)
        }
    }

    @discardableResult
    public func open(url: URL, draftStore: ComposerDraftStore? = nil) -> Bool {
        link(from: url).map { open($0, draftStore: draftStore) } ?? false
    }

    /// The link of a URL this build takes.
    func link(from url: URL) -> GoatDeepLink? {
        guard let scheme = url.scheme, GoatDeepLink.acceptsScheme(scheme, registered: linkSchemes) || scheme.lowercased() == "https" else { return nil }
        return GoatDeepLink.parse(url)
    }
}
