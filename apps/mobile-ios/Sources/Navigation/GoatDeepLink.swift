import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What an app link or a push opens. Rust checks and reads both, this maps them to screens.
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

    /// GOAT's own sites, as in Rust `links/parser.rs`. A message must not lead to their pages that act on the app.
    static let ownSites: Set<String> = [
        "trygoat.ai",
        "app.trygoat.ai",
        "nightly.app.trygoat.ai",
        "goat.si",
        "www.goat.si",
        "app.goat.si",
    ]
    /// Sites that only pair, as in Rust `PEN_PAIRING_HOSTS`.
    static let pairingSites: Set<String> = ["goat2.app", "pair.goat.si"]

    public static func registeredSchemes(infoDictionary: [String: Any]?) -> Set<String> {
        Set(((infoDictionary?["CFBundleURLTypes"] as? [[String: Any]]) ?? []).flatMap { ($0["CFBundleURLSchemes"] as? [String]) ?? [] }.map { $0.lowercased() })
    }

    public static let appSchemes: Set<String> = registeredSchemes(infoDictionary: Bundle.main.infoDictionary)

    public static func acceptsScheme(_ scheme: String, registered: Set<String> = appSchemes) -> Bool {
        registered.contains(scheme.lowercased())
    }

    /// Whether this build can read links at all. A check that has to refuse what it cannot read asks for it.
    static let isReadable: Bool = {
        #if canImport(GoatClientCore)
        true
        #else
        false
        #endif
    }()

    /// A link that passed every check of Rust `links/app_link.rs`: decoded, and with the prompt of a thread link kept apart.
    struct Page {
        let path: [String]
        let query: [String: String]
        var rawQuery = ""
        var namesMachine = false
        var prompt: Result<LinkedPrompt, PromptLinkError>?
    }

    /// Nil for a link that must not open, and for every link in a build without the Rust core.
    static func page(of link: String) -> Page? {
        #if canImport(GoatClientCore)
        guard let link = try? GoatClientCore.readAppLink(rawUrl: link) else { return nil }
        let rawQuery = link.address.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false).dropFirst().first.map(String.init)
        let prompt: Result<LinkedPrompt, PromptLinkError>? = switch link.prompt {
        case .text(let text, let hidden): .success(LinkedPrompt(text: text, hiddenCharacters: Int(hidden)))
        case .refused(.tooLong): .failure(.promptTooLong)
        case .refused(.onlyHiddenCharacters): .failure(.promptOnlyHidden)
        case nil: nil
        }
        return Page(path: link.path, query: link.query, rawQuery: rawQuery ?? "", namesMachine: link.namesMachine, prompt: prompt)
        #else
        return nil
        #endif
    }

    public static func parse(_ url: URL) -> GoatDeepLink? { page(of: url.absoluteString).flatMap(link) }

    /// A path of the app, without scheme: `threads/env-1/thread-9`.
    public static func parse(path: String) -> GoatDeepLink? {
        page(of: "goat2://" + path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))).flatMap(link)
    }

    /// Parses an `https://` Universal Link only (`U-P0-11`).
    public static func parseUniversalLink(_ url: URL) -> GoatDeepLink? { url.scheme?.lowercased() == "https" ? parse(url) : nil }

    /// Whether a thread link says which computer it is on. The computer may go by another id than the app's.
    public static func namesMachine(_ url: URL) -> Bool { page(of: url.absoluteString)?.namesMachine ?? false }

    /// The screen of a page, or nil when this app has none for it.
    private static func link(to page: Page) -> GoatDeepLink? {
        let path = page.path, query = page.query
        if path == ["share-handoff"] {
            guard let id = query["id"]?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty else { return .shareHandoff(id: nil) }
            return IncomingShareDraftRouter.validateShareHandoffID(id).map { .shareHandoff(id: $0) }
        }
        if path == ["new"], !Set(query.keys).isDisjoint(with: PromptLinksResolver.promptLinkParamKeys) {
            return .promptLink(PromptLinksResolver.parseNewThreadLink(query: page.rawQuery))
        }
        if path.count == 1, let tab = WorkspaceTab(rawValue: path[0]) { return .tab(tab) }
        if path.starts(with: ["new", "draft"]) { return draftLink(segments: path, query: query) }
        guard let match = GoatLinkMatcher.match(path), let route = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        if let prompt = page.prompt, case .thread(.existing(let ref)) = route { return .threadPrompt(ref, prompt) }
        switch route.name {
        case .settings: return .settingsTab
        case .thread, .pullRequest, .goatBot: return .detail(route)
        default: return route.name.isSettingsPage ? .settingsPage(route) : .route(route)
        }
    }

    #if canImport(GoatClientCore)
    static func mapRustDeepLinkTarget(_ target: GoatClientCore.FfiDeepLinkTarget) -> GoatDeepLink? {
        switch target {
        case .thread(let envID, let threadID, _): .detail(.thread(.existing(GoatThreadRef(environmentId: envID, threadId: threadID))))
        case .bot(let envID, let botID, _): (botID == nil && envID == nil) ? .tab(.bots) : .detail(.goatBot(botId: botID, rosterEnvironmentId: envID))
        case .inbox, .approval: .tab(.inbox)
        case .settings(let section): section == nil ? .settingsTab : nil
        case .pairing(let code, let relay): pairing(code: code, relay: relay)
        case .pullRequest: .tab(.threads)
        }
    }

    private static func pairing(code: String?, relay: String?) -> GoatDeepLink {
        .route(.pair(.pairingLink(["code": code, "relay": relay].compactMapValues { $0 })))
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

    // MARK: - Pushes (Rust `normalize_push_payload_json`)

    public static func fromNotificationUserInfo(_ userInfo: [AnyHashable: Any]) -> GoatDeepLink? {
        #if canImport(GoatClientCore)
        // The thread id of the alert only groups alerts. It names no place to open.
        guard let push = normalizedPush(userInfo.filter { $0.key as? String != "aps" }) else { return nil }
        if case .silentDismiss = push.route { return nil }
        if case .ignore("test_notification") = push.route { return nil }
        if let link = push.details.explicitUrl {
            guard let url = URL(string: link), let scheme = url.scheme?.lowercased(),
                  PairingLinkParser.acceptedPairLinkSchemes.contains(scheme) || acceptsScheme(scheme) else { return nil }
            return parse(url)
        }
        return link(to: push)
        #else
        return nil
        #endif
    }

    public static func isSilentNotificationDismiss(_ userInfo: [AnyHashable: Any]) -> Bool {
        #if canImport(GoatClientCore)
        if case .silentDismiss = normalizedPush(userInfo)?.route { return true }
        #endif
        return false
    }

    public static func notificationDismissIdentifiers(from userInfo: [AnyHashable: Any]) -> (threadID: String?, requestID: String?, badgeCount: Int?) {
        #if canImport(GoatClientCore)
        let push = normalizedPush(userInfo)
        return (push?.threadId, push?.requestId, push?.badgeCount.map(Int.init))
        #else
        return (nil, nil, nil)
        #endif
    }

    #if canImport(GoatClientCore)
    private static func normalizedPush(_ userInfo: [AnyHashable: Any]) -> GoatClientCore.FfiNormalizedPushNotification? {
        func json(_ value: Any) -> Any? {
            switch value {
            case let text as String: text
            case let number as NSNumber: number
            case let url as URL: url.absoluteString
            case let values as [AnyHashable: Any]:
                Dictionary(uniqueKeysWithValues: values.compactMap { key, value in (key as? String).flatMap { key in json(value).map { (key, $0) } } })
            case let values as [Any]: values.compactMap(json)
            default: nil
            }
        }
        guard let payload = json(userInfo), JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(withJSONObject: payload) else { return nil }
        return try? GoatClientCore.normalizePushPayloadJson(platform: .apns, payloadJson: String(decoding: data, as: UTF8.self))
    }

    private static func link(to push: GoatClientCore.FfiNormalizedPushNotification) -> GoatDeepLink? {
        func thread(_ env: String?, _ id: String) -> GoatThreadRef {
            guard let env else { return GoatThreadRef(environmentId: HostScopedThreadID.environmentID(from: id) ?? "", threadId: id) }
            return GoatThreadRef(environmentId: env, threadId: HostScopedThreadID.format(environmentID: env, threadID: id))
        }
        func chat(_ env: String?, _ id: String) -> GoatDeepLink { .detail(.thread(.existing(thread(env, id)))) }
        let details = push.details
        switch push.route {
        case .silentDismiss, .page: return nil
        case .ignore(let reason):
            guard reason == "no_routable_target", let env = push.environmentId ?? push.machineId else { return nil }
            return .settingsPage(.settingsEnvironmentDetail(environmentId: env))
        // A bot can have several chats. The thread says which one, and opens in Bot Chat (GoatNavigator+BotChat.swift).
        case .bot(let env, let machine, let botID, let threadID):
            return threadID.map { chat(env ?? machine, $0) } ?? .detail(.goatBot(botId: botID, rosterEnvironmentId: env ?? machine))
        case .artifact(let env, let machine, let artifactID, let threadID):
            guard let env = env ?? machine else { return threadID.map { chat(nil, $0) } ?? .tab(.library) }
            var params = ["environmentId": env, "artifactId": artifactID]
            params["machineLabel"] = details.machineLabel
            params["version"] = details.version.map(String.init)
            if details.showActions { params["showActions"] = "true" }
            return .route(.artifactViewer(GoatRouteParams(params)))
        case .pullRequest(let env, let machine, let repository, let number, let host, let threadID):
            let env = env ?? machine
            if let env, let projectID = details.projectId, let repository, let number = number.flatMap(Int.init(exactly:)) {
                return .detail(.pullRequest(
                    environmentId: env, projectId: projectID, repository: repository, number: number, host: host,
                    threadId: threadID.map { thread(env, $0).threadId }, navigationUrl: details.navigationUrl
                ))
            }
            return threadID.map { .route(.threadPullRequests(thread(env, $0))) } ?? .route(.pullRequests)
        case .decision(let env, let machine, let decisionID, let requestID, let threadID):
            if let threadID { return chat(env ?? machine, threadID) }
            return push.kind == "needs_you" && decisionID == nil && requestID == nil ? .tab(.inbox) : .route(.decisions)
        case .handoff(let env, let machine, _, let threadID): return threadID.map { chat(env ?? machine, $0) } ?? .route(.decisions)
        case .thread(let env, let machine, let threadID, _): return chat(env ?? machine, threadID)
        case .inbox(_, _, let filter): return filter == "artifacts" ? .tab(.library) : .tab(.inbox)
        case .pairing(let code, let relay): return pairing(code: code, relay: relay)
        case .settings: return .settingsTab
        }
    }
    #endif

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
