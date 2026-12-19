import Foundation

/// What an app link opens, resolved the way RN's linking config does (`App.tsx:231-257`,
/// `lib/appLinking.ts:47-206`).
public enum GoatDeepLink: Equatable, Sendable {
    /// `goat2://bots|threads|inbox|library`: reset to the workspace on that tab (`workspaceTabLinkAction`).
    case tab(WorkspaceTab)
    /// `goat2://settings`: the Settings tab.
    case settingsTab
    /// `goat2://settings/<page>`: that page above the Settings list (`settingsLinkAction`).
    case settingsPage(GoatRoute)
    /// Thread, PullRequest and GoatBot links become the workspace page (`workspaceDetailLinkAction`,
    /// `workspace-detail-selection.ts:264-272`).
    case detail(GoatRoute)
    /// `new/draft[/<screen>]`: a Thread draft becomes the workspace page and the linked draft screen opens
    /// above it (`restoreDraftLinkState`, `appLinking.ts:120-141`).
    case draft(GoatThreadDraft, then: GoatRoute?)
    /// `goat2://new?prompt=...` (and `repo`, `pr`, `provider`, `model`): RN's prompt-link resolver takes it before
    /// the NewTaskProject route (`usePromptLinkResolver.ts`, `prompt-link-model.ts:3-17`).
    case promptLink(Result<NewThreadLink, PromptLinkError>)
    /// Any other linked route opens on top with its presentation (React Navigation's navigate action).
    case route(GoatRoute)

    /// The URL schemes a bundle registers (`CFBundleURLTypes`), lowercased.
    public static func registeredSchemes(infoDictionary: [String: Any]?) -> Set<String> {
        let types = infoDictionary?["CFBundleURLTypes"] as? [[String: Any]] ?? []
        return Set(types.flatMap { ($0["CFBundleURLSchemes"] as? [String]) ?? [] }.map { $0.lowercased() })
    }

    /// The schemes this build registers, read from its own URL types so the two cannot drift: Preview
    /// `goat2-native`, Dev `goat2-native-dev`, production cutover `goat2` (`GOAT_URL_SCHEME` in `Configs/*.xcconfig`).
    /// The Preview and Dev schemes differ from RN's `goat2-dev` and `goat2-preview` (`mobileAppIdentity.ts:20-41`) so
    /// the native app installs beside the RN app without two apps claiming one scheme.
    public static let appSchemes: Set<String> = registeredSchemes(infoDictionary: Bundle.main.infoDictionary)

    /// Whether a link with `scheme` belongs to this build (case-insensitive). The one check for every app link and
    /// return URL the build receives, so they read one source (`appSchemes`).
    public static func acceptsScheme(_ scheme: String, registered: Set<String> = appSchemes) -> Bool {
        registered.contains(scheme.lowercased())
    }

    /// Parses a link's route. Returns `nil` for links RN does not route (`shouldHandleAppLink`) or that match no
    /// route. Which schemes the app takes is `GoatNavigator.open(url:)`'s check.
    public static func parse(_ url: URL) -> GoatDeepLink? {
        guard url.scheme != nil else { return nil }
        let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        // Keep empty segments: `threads//thr-1/files` is an incomplete thread link (`appLinking.ts:72-83`).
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

    /// Path form of `parse(_:)`, without scheme: e.g. `threads/env-1/thread-9`.
    public static func parse(path rawPath: String, query: [String: String] = [:]) -> GoatDeepLink? {
        let path = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        // A scheme-only link and the links RN filters out (approval, OAuth return, dev launcher, cloud-only
        // screens this build does not have) open nothing (`appLinking.ts:11-38`).
        guard !path.isEmpty, !isFiltered(path) else { return nil }
        let segments = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)

        if segments.count == 1, let tab = WorkspaceTab(rawValue: segments[0].lowercased()) {
            return .tab(tab)
        }
        // `threads/env-1` or `threads//thread-1` lands on Threads (`isIncompleteThreadLinkPath`).
        if segments.first?.lowercased() == "threads", segments.count >= 2,
           segments.count == 2 || segments[1].isEmpty || segments[2].isEmpty {
            return .tab(.threads)
        }
        if segments.count >= 2, segments[0] == "new", segments[1] == "draft" {
            return draftLink(segments: segments, query: query)
        }
        guard let match = GoatLinkMatcher.match(segments) else { return nil }
        guard let route = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        switch route.name {
        case .settings:
            return .settingsTab
        case .thread, .pullRequest, .goatBot:
            return .detail(route)
        default:
            return route.name.isSettingsPage ? .settingsPage(route) : .route(route)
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

    /// RN keeps the link's params as the draft, minus the checkout (`branch`, `worktreePath`) that the draft
    /// screen takes from the draft itself.
    private static func draftLink(segments: [String], query: [String: String]) -> GoatDeepLink? {
        var extras = query
        for key in ["branch", "worktreePath", "environmentId", "projectId", "requestId", "defaultMachine"] {
            extras[key] = nil
        }
        let draft = GoatThreadDraft(
            requestId: query["requestId"] ?? UUID().uuidString,
            environmentId: query["environmentId"],
            projectId: query["projectId"],
            defaultMachine: query["defaultMachine"] == "1",
            extras: extras
        )
        guard segments.count > 2 else { return .draft(draft, then: nil) }
        guard let match = GoatLinkMatcher.match(segments),
              match.name != .thread,
              let screen = GoatLinkMatcher.route(for: match, query: query) else { return nil }
        return .draft(draft, then: screen)
    }
}

extension GoatNavigator {
    /// Applies a parsed link. Tab and Settings links reset the stack like RN's link actions do.
    @discardableResult
    public func open(_ link: GoatDeepLink) -> Bool {
        // A pairing link while a pairing form is open refills that form (lane S1b, `AddEnvironmentNavigation.swift`).
        if deliverPairingLink(link) { return true }
        switch link {
        case .tab(let tab):
            presentations = []
            // RN resets to Home with that tab and no page, even with columns (`appLinking.ts:99-122`).
            showTab(tab, force: true)
            path = []
            return true
        case .settingsTab:
            presentations = []
            return showSettingsTab(force: true)
        case .settingsPage(let page):
            return openSettings(page)
        case .detail(let route):
            return selectDetail(route)
        case .draft(let draft, let screen):
            guard selectDetail(.thread(.draft(draft))) else { return false }
            if let screen { return navigate(screen) }
            return true
        case .promptLink(let link):
            return openPromptLink(link)
        case .route(let route):
            return navigate(route)
        }
    }

    /// RN `Linking` entry point: parses and opens an app URL. Returns `false` for links RN does not route.
    @discardableResult
    public func open(url: URL) -> Bool {
        guard let scheme = url.scheme, GoatDeepLink.acceptsScheme(scheme, registered: linkSchemes) else { return false }
        guard let link = GoatDeepLink.parse(url) else { return false }
        return open(link)
    }
}
