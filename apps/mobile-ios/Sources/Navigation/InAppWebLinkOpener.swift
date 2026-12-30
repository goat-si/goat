import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Where a tapped web link came from. Its computer decides which projects match and what "localhost" means.
public struct InAppWebLinkContext: Sendable, Equatable {
    public var environmentID: String
    /// The project the link came from, tried first.
    public var projectID: String?
    public var threadID: String?

    public init(environmentID: String, projectID: String? = nil, threadID: String? = nil) {
        self.environmentID = environmentID
        self.projectID = projectID
        self.threadID = threadID
    }
}

/// A pull request or issue page on GitHub, GitLab, Gitea/Forgejo or Bitbucket.
public struct ForgeWebLink: Sendable, Equatable {
    public enum Kind: Sendable, Equatable { case pullRequest, issue }

    public let kind: Kind
    /// Lower case, with the port when the link has one.
    public let host: String
    public let repository: String
    public let number: Int

    public init(kind: Kind, host: String, repository: String, number: Int) {
        self.kind = kind
        self.host = host
        self.repository = repository
        self.number = number
    }

    public static func parse(_ rawURL: String) -> ForgeWebLink? {
        guard ThreadGitPullRequestRouting.allowedExternalWebURL(rawURL) != nil else { return nil }
        #if canImport(GoatClientCore)
        if let link = try? GoatClientCore.parsePullRequestLink(url: rawURL) {
            return ForgeWebLink(kind: .pullRequest, host: link.host, repository: link.repository, number: Int(link.number))
        }
        if let link = try? GoatClientCore.parseIssueLink(url: rawURL) {
            return ForgeWebLink(kind: .issue, host: link.host, repository: link.repository, number: Int(link.number))
        }
        return nil
        #else
        return parseInSwift(rawURL)
        #endif
    }

    /// The rules of `goat2-client-core` `domains/prs/links.rs`, for builds without the Rust core.
    static func parseInSwift(_ rawURL: String) -> ForgeWebLink? {
        guard let url = URLComponents(string: rawURL), let name = url.host?.lowercased(), !name.isEmpty else { return nil }
        let host = url.port.map { "\(name):\($0)" } ?? name
        let segments = url.percentEncodedPath.split(separator: "/").map(String.init)
        func page(scoped: Set<String>, plain: Set<String>) -> (repositoryEnd: Int, page: Int)? {
            if let at = segments.indices.first(where: { $0 >= 2 && $0 + 2 < segments.count && segments[$0] == "-" && scoped.contains(segments[$0 + 1]) }) {
                return (at, at + 1)
            }
            return segments.indices.first { $0 >= 2 && $0 + 1 < segments.count && plain.contains(segments[$0]) }.map { ($0, $0) }
        }
        func link(_ kind: Kind, at found: (repositoryEnd: Int, page: Int)?) -> ForgeWebLink? {
            guard let found else { return nil }
            let repository = segments[..<found.repositoryEnd]
            guard !repository.contains("."), !repository.contains(".."),
                  let number = UInt32(segments[found.page + 1]), number > 0 else { return nil }
            return ForgeWebLink(kind: kind, host: host, repository: repository.joined(separator: "/"), number: Int(number))
        }
        return link(.pullRequest, at: page(scoped: ["merge_requests"], plain: ["pull", "pulls", "merge_requests", "pull-requests"]))
            ?? link(.issue, at: page(scoped: ["issues", "work_items"], plain: ["issues"]))
    }
}

public enum InAppWebLinkDestination: Equatable, Sendable {
    case inApp(GoatRoute)
    case external(URL)
    /// A server on the computer itself, which this device has no direct way to.
    case unreachable(address: String, computer: String)
    /// Not a web link that may be opened.
    case refused
}

/// Decides where a tapped web link opens, for every screen (Web `openPullRequestLink.ts`, RN `pullRequestNavigation.ts` and
/// `openEnvironmentUrl.ts`).
public enum InAppWebLinkOpener {
    public static func destination(
        for rawURL: String, context: InAppWebLinkContext?, opensInApp: Bool, projects: [PullRequestProjectOption],
        machines: [MachineSummary], canDraw: (GoatRoute) -> Bool
    ) -> InAppWebLinkDestination {
        guard let url = ThreadGitPullRequestRouting.allowedExternalWebURL(rawURL), !actsOnTheApp(url) else { return .refused }
        if let host = url.host, isLoopback(host) { return loopback(url, on: context.flatMap { context in machines.first { $0.id == context.environmentID } }) }
        guard opensInApp, let context, let link = ForgeWebLink.parse(rawURL),
              let project = projectID(for: link, context: context, projects: projects) else { return .external(url) }
        let route: GoatRoute = switch link.kind {
        case .pullRequest:
            .pullRequest(
                environmentId: context.environmentID, projectId: project, repository: link.repository, number: link.number,
                host: link.host, threadId: context.threadID, navigationUrl: rawURL
            )
        case .issue:
            .issueDetail(
                environmentID: context.environmentID, projectID: project, host: link.host, repository: link.repository,
                number: link.number, navigationURL: rawURL,
                threadID: context.threadID.flatMap { LiveSurfaceThreadIds.isRemoteMachineThread($0) ? $0 : nil }
            )
        }
        return canDraw(route) ? .inApp(route) : .external(url)
    }

    /// A page of GOAT's own sites that connects a computer, signs in, decides a request or confirms a Git action. An agent, or a
    /// page it quotes, can write any link into a message, and the browser could lead such a page back into the app. An `http`
    /// address counts too, because the site sends it on to `https`. The same rule as Android's `isWebLinkNeverFromAMessage`.
    static func actsOnTheApp(_ url: URL) -> Bool {
        guard var parts = URLComponents(url: url, resolvingAgainstBaseURL: false), var host = parts.host?.lowercased() else { return false }
        if host.hasSuffix(".") { host.removeLast() }
        if GoatDeepLink.pairingSites.contains(host) { return parts.query != nil || !["", "/"].contains(parts.path) }
        guard GoatDeepLink.ownSites.contains(host) else { return false }
        guard GoatDeepLink.isReadable else { return true }
        // Read as the app would read it, whatever the address adds around the page.
        parts.scheme = "https"
        parts.host = host
        parts.port = nil
        parts.user = nil
        parts.password = nil
        // A browser takes "." and ".." out of an address, also written as "%2e", before it asks for the page. It counts empty
        // segments, and "%2f" is no separator to it.
        var steps: [String] = []
        for step in parts.percentEncodedPath.split(separator: "/", omittingEmptySubsequences: false).dropFirst() {
            switch step.lowercased().replacingOccurrences(of: "%2e", with: ".") {
            case ".": continue
            case "..": _ = steps.popLast()
            default: steps.append(String(step))
            }
        }
        // The site may read what is left more freely.
        let segments = steps.flatMap { ($0.removingPercentEncoding ?? $0).lowercased().split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init) }
        if segments.contains("..") { return true }
        parts.path = "/" + segments.joined(separator: "/")
        if let first = segments.first, ["approve", "web-login", "mesh-join", "connect-onboarding", "oauth", "pair"].contains(first) { return true }
        if segments.starts(with: ["settings", "auth"]) { return true }
        if segments.isEmpty { return false }
        // Only the page counts, not what a query or a doubled slash does to the strict parser. What the core refuses stays here,
        // and a page that only the site has opens there.
        guard let page = GoatDeepLink.parse(path: segments.joined(separator: "/")) ?? parts.url.flatMap(GoatDeepLink.parse) else {
            return parts.url.flatMap { GoatDeepLink.page(of: $0.absoluteString) } == nil
        }
        let route: GoatRoute? = switch page {
        case .route(let route), .detail(let route), .settingsPage(let route): route
        default: nil
        }
        return route.map { [.pair, .connectionsNew, .settingsEnvironmentNew, .gitConfirm, .decisions].contains($0.name) } ?? false
    }

    /// A project of the link's own repository on that computer, the one the link came from first. Without one, any project
    /// on the same forge host lends its sign-in, as on Web and RN.
    static func projectID(for link: ForgeWebLink, context: InAppWebLinkContext, projects: [PullRequestProjectOption]) -> String? {
        let own = projects.filter { $0.environmentId == context.environmentID }
        // The project list may not have arrived yet. The source project is still the best answer for a forge everyone knows,
        // while another host with such a path may be no forge at all.
        guard !own.isEmpty else {
            guard ["github.com", "gitlab.com", "bitbucket.org", "codeberg.org"].contains(link.host) else { return nil }
            return context.projectID.flatMap { $0.isEmpty ? nil : $0 }
        }
        let ordered = own.filter { $0.projectId == context.projectID } + own.filter { $0.projectId != context.projectID }
        let hosts = Set([link.host, link.host.split(separator: ":").first.map(String.init) ?? link.host])
        let keys = Set(hosts.map { "\($0)/\(link.repository)".lowercased() })
        func key(_ project: PullRequestProjectOption) -> String { project.repositoryCanonicalKey?.lowercased() ?? "" }
        return (ordered.first { keys.contains(key($0)) } ?? ordered.first { project in hosts.contains { key(project).hasPrefix("\($0)/") } })?.projectId
    }

    /// "localhost" in a link means the computer it came from, never this phone.
    private static func loopback(_ url: URL, on machine: MachineSummary?) -> InAppWebLinkDestination {
        guard let machine, var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return .external(url) }
        let port = url.port.map { ":\($0)" } ?? ""
        let unreachable = InAppWebLinkDestination.unreachable(address: (url.host ?? "") + port, computer: machine.name)
        guard machine.routeKind != .penRelay, let host = hostName(of: machine.hostAddress), !isLoopback(host), isPrivateNetwork(host) else {
            return unreachable
        }
        parts.host = host
        return parts.url.map { .external($0) } ?? unreachable
    }

    private static func hostName(of address: String) -> String? {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains(where: \.isWhitespace) else { return nil }
        return URLComponents(string: trimmed.contains("://") ? trimmed : "http://\(trimmed)")?.host.flatMap { $0.isEmpty ? nil : $0 }
    }

    static func isLoopback(_ host: String) -> Bool {
        let name = bare(host)
        return name == "localhost" || name.hasSuffix(".localhost") || name == "::1" || name == "0.0.0.0" || ipv4(name)?[0] == 127
    }

    /// `packages/goat2-client/src/shared/hostClassification.ts` isPrivateNetworkHost.
    static func isPrivateNetwork(_ host: String) -> Bool {
        let name = bare(host)
        if let parts = ipv4(name) {
            return parts[0] == 10 || parts[0] == 127 || (parts[0] == 172 && (16...31).contains(parts[1]))
                || (parts[0] == 192 && parts[1] == 168) || (parts[0] == 169 && parts[1] == 254)
                || (parts[0] == 100 && (64...127).contains(parts[1]))
        }
        if name.contains(":") {
            guard let first = name.split(separator: ":", omittingEmptySubsequences: false).first, let word = UInt16(first, radix: 16) else { return false }
            return word & 0xFE00 == 0xFC00 || word & 0xFFC0 == 0xFE80
        }
        return !name.contains(".") || [".local", ".home.arpa", ".ts.net"].contains { name.hasSuffix($0) }
    }

    private static func bare(_ host: String) -> String {
        var name = host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if name.hasSuffix(".") { name.removeLast() }
        return name
    }

    private static func ipv4(_ name: String) -> [Int]? {
        let parts = name.split(separator: ".", omittingEmptySubsequences: false).map { Int($0) }
        guard parts.count == 4, parts.allSatisfy({ $0 != nil && (0...255).contains($0!) }) else { return nil }
        return parts.compactMap { $0 }
    }
}

/// Why a tapped link opened nothing.
public enum GoatLinkAlert: Equatable, Sendable {
    case ambiguousThread
    case unreachable(address: String, computer: String)
    /// A link into the app that names no page of this version.
    case noPage

    func title(locale: Locale) -> String {
        switch self {
        case .ambiguousThread: return GoatL10n.sourceText("Thread unavailable", ko: "스레드 사용 불가", locale: locale)
        case .unreachable, .noPage: return GoatL10n.sourceText("Unable to open link", ko: "링크를 열 수 없어요", locale: locale)
        }
    }

    func message(locale: Locale) -> String {
        switch self {
        case .ambiguousThread:
            return GoatL10n.sourceText(
                "More than one machine has a thread with this id.", ko: "이 ID의 스레드가 둘 이상의 기기에 있어요.", locale: locale
            )
        case .noPage:
            return GoatL10n.sourceText("This app has no page for this link.", ko: "이 링크를 열 수 있는 화면이 앱에 없어요.", locale: locale)
        case .unreachable(let address, let computer):
            return GoatL10n.sourceText(
                "\(address) runs on \(computer), and this device has no direct connection to it. Open the link in a browser on that computer.",
                ko: "\(address)은(는) \(computer)에서 실행 중이고 이 기기와 직접 연결되어 있지 않아요. 그 컴퓨터의 브라우저에서 링크를 여세요.",
                locale: locale
            )
        }
    }
}

extension WorkspaceViewModel {
    /// What the screen on top belongs to, for a link that does not say (RN reads the focused route's params).
    var webLinkContext: InAppWebLinkContext? {
        guard let top = navigator.presentations.last.map({ $0.path.last ?? $0.root }) ?? navigator.path.last else { return nil }
        let context: InAppWebLinkContext
        if let ref = top.threadRef {
            let environment = ref.environmentId.isEmpty ? HostScopedThreadID.environmentID(from: ref.threadId) ?? "" : ref.environmentId
            let thread = threads.first { $0.id == ref.threadId && ($0.machineID.isEmpty || $0.machineID == environment) }
            context = InAppWebLinkContext(environmentID: environment, projectID: thread?.projectID, threadID: ref.threadId)
        } else if let source = top.webLinkSource {
            context = source
        } else {
            return nil
        }
        return context.environmentID.isEmpty ? nil : context
    }

    /// Opens a web link where it belongs. `openExternal` gets the ones for the browser. False when nothing may open.
    @discardableResult
    public func openWebLink(_ url: URL, context: InAppWebLinkContext? = nil, openExternal: (URL) -> Void) -> Bool {
        let catalog = (client as? any PullRequestEnvironmentCatalogProviding)?.cachedPullRequestEnvironmentsAndProjects()
        let destination = InAppWebLinkOpener.destination(
            for: url.absoluteString, context: context ?? webLinkContext,
            opensInApp: SettingsPreferences.app.document.resolvedPullRequestLinksOpenInApp,
            projects: catalog?.projects ?? [], machines: machines, canDraw: navigator.registry.canDraw
        )
        switch destination {
        case .inApp(let route):
            return navigator.aboveLocalSheets { $0.navigate(route) }
        case .external(let url): openExternal(url)
        case .unreachable(let address, let computer):
            return navigator.aboveLocalSheets { navigator in
                navigator.linkAlert = .unreachable(address: address, computer: computer)
                return true
            }
        case .refused: return false
        }
        return true
    }

    /// A `goat-thread://` link outside a thread's own feed, such as in a pull request, an issue, a file or a note.
    @discardableResult
    public func openThreadReference(_ reference: String) -> Bool {
        let environment = webLinkContext?.environmentID ?? activeMachine?.id ?? ""
        let current = webLinkContext?.threadID
        switch resolveLinkedThread(threadID: reference, currentEnvironmentID: environment, currentThreadID: current) {
        case .ambiguous:
            return navigator.aboveLocalSheets { navigator in
                navigator.linkAlert = .ambiguousThread
                return false
            }
        case .resolved(let ref):
            guard navigator.canOpen(.thread) else { return false }
            return navigator.aboveLocalSheets { navigator in
                // The thread is open under the sheet, itself or behind the page there.
                if !navigator.presentations.isEmpty, navigator.path.suffix(2).contains(.thread(.existing(ref))) {
                    navigator.presentations = []
                    guard navigator.presentations.isEmpty else { return false }
                }
                return navigator.openLinkedThread(ref)
            }
        }
    }
}

extension GoatRoute {
    /// The computer and project of a page that is not a thread's.
    var webLinkSource: InAppWebLinkContext? {
        func target(_ target: GoatPullRequestTarget) -> InAppWebLinkContext {
            InAppWebLinkContext(environmentID: target.environmentId, projectID: target.projectId, threadID: target.threadId)
        }
        switch self {
        case .pullRequest(let environment, let project, _, _, _, let thread, _):
            return InAppWebLinkContext(environmentID: environment, projectID: project, threadID: thread)
        case .issueDetail(let environment, let project, _, _, _, _, let thread):
            return InAppWebLinkContext(environmentID: environment, projectID: project, threadID: thread)
        case .projectFiles(let environment, let project, _, _):
            return InAppWebLinkContext(environmentID: environment, projectID: project)
        case .pullRequestGuideStop(let params): return target(params.target)
        case .pullRequestFile(let params): return target(params.target)
        case .pullRequestFiles(let params): return target(params.target)
        case .pullRequestDiscussion(let params): return target(params.target)
        case .pullRequestInlineComment(let params): return target(params.target)
        case .pullRequestReview(let params): return target(params.target)
        case .pullRequestEdit(let params): return target(params.target)
        case .pullRequestReviewers(let params), .pullRequestLabels(let params): return target(params)
        case .note(let environment, _), .mediaStudio(let environment), .settingsEnvironmentDetail(let environment):
            return InAppWebLinkContext(environmentID: environment)
        case .goatBot(_, let environment): return environment.map { InAppWebLinkContext(environmentID: $0) }
        case .artifactViewer(let params), .noteConflict(let params), .noteStartWork(let params):
            return params["environmentId"].map { InAppWebLinkContext(environmentID: $0) }
        case .threadFiles(let context), .threadFile(let context, _, _):
            return InAppWebLinkContext(environmentID: context.environmentId, projectID: context.projectId)
        default: return nil
        }
    }
}

private struct GoatOpenWebLinkKey: EnvironmentKey {
    static let defaultValue: (@MainActor @Sendable (URL, InAppWebLinkContext?) -> Bool)? = nil
}

public extension EnvironmentValues {
    /// Opens a web link in the app when it is a pull request or issue the computer can show, else in the browser. Without a
    /// context the page on top says which computer the link belongs to. A button that means the browser keeps `openURL`.
    var goatOpenWebLink: (@MainActor @Sendable (URL, InAppWebLinkContext?) -> Bool)? {
        get { self[GoatOpenWebLinkKey.self] }
        set { self[GoatOpenWebLinkKey.self] = newValue }
    }
}

/// Gives every screen and sheet below the app root the in-app link openers.
struct GoatInAppLinks: ViewModifier {
    @Environment(\.openURL) private var openURL
    let workspace: WorkspaceViewModel

    func body(content: Content) -> some View {
        content
            .environment(\.goatOpenThreadReference, { @Sendable [weak workspace] reference in
                Task { @MainActor in _ = workspace?.openThreadReference(reference) }
            })
            .environment(\.goatOpenWebLink, { @MainActor @Sendable [weak workspace] url, context in
                workspace?.openLink(url, context: context, openExternal: { openURL($0) }) ?? false
            })
            .environment(\.openURL, OpenURLAction { [weak workspace] url in
                guard GoatAppLink.isAppLink(url) else { return .systemAction }
                return MainActor.assumeIsolated { workspace?.openLink(url, context: nil, openExternal: { _ in }) == true } ? .handled : .discarded
            })
            .modifier(GoatLinkAlertModifier(navigator: workspace.navigator, level: 0))
            #if canImport(UIKit) && os(iOS)
            .background { GoatLocalSheetsAnchor(navigator: workspace.navigator).accessibilityHidden(true) }
            #endif
    }
}

/// Shows a link alert over the topmost layer, since a page under a sheet cannot present one.
struct GoatLinkAlertModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let navigator: GoatNavigator
    let level: Int

    func body(content: Content) -> some View {
        let shown = navigator.presentations.count == level ? navigator.linkAlert : nil
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content.alert(
            shown?.title(locale: effectiveLocale) ?? "",
            isPresented: Binding(get: { shown != nil }, set: { if !$0 { navigator.linkAlert = nil } }),
            presenting: shown
        ) { _ in
            Button(role: .cancel) {} label: { Text(GoatL10n.sourceText("OK", locale: effectiveLocale)) }
        } message: { alert in
            Text(alert.message(locale: effectiveLocale))
        }
    }
}
