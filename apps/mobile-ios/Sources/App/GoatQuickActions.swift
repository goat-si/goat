import SwiftUI
#if canImport(UIKit) && os(iOS)
import UIKit
#endif

/// A thread the Home Screen menu offers again (RN `RecentThreadShortcut`, `features/shortcuts/appShortcuts.ts`).
struct GoatRecentThread: Codable, Equatable, Sendable {
    var environmentID: String
    var threadID: String
    var title: String
}

struct GoatQuickAction: Equatable, Sendable {
    let type: String
    let title: String
    let symbol: String
    /// The in-app path it opens. The deep link matcher reads it, like a link from outside.
    let href: String
}

/// The app icon's quick actions, New task and the threads opened last.
enum GoatQuickActions {
    static let maxRecentThreads = 3
    static let newTaskHref = "/new"
    static let newTaskType = "si.goat.quick-action.new-task"
    static let threadType = "si.goat.quick-action.thread"
    static let hrefKey = "href"

    /// Puts an opened thread first. An empty title keeps the one already known.
    static func recording(_ opened: GoatRecentThread, in recents: [GoatRecentThread]) -> [GoatRecentThread] {
        guard !opened.environmentID.isEmpty, !opened.threadID.isEmpty else { return recents }
        func isSame(_ other: GoatRecentThread) -> Bool {
            other.environmentID == opened.environmentID && other.threadID == opened.threadID
        }
        var entry = opened
        if entry.title.isEmpty, let known = recents.first(where: isSame) { entry.title = known.title }
        return Array(([entry] + recents.filter { !isSame($0) }).prefix(maxRecentThreads))
    }

    /// Drops threads of computers that are no longer paired and takes over new titles.
    static func reconciled(
        _ recents: [GoatRecentThread], pairedEnvironmentIDs: Set<String>, title: (GoatRecentThread) -> String?
    ) -> [GoatRecentThread] {
        recents.filter { pairedEnvironmentIDs.contains($0.environmentID) }.map { recent in
            var recent = recent
            if let current = title(recent), !current.isEmpty { recent.title = current }
            return recent
        }
    }

    static func actions(recents: [GoatRecentThread], locale: Locale) -> [GoatQuickAction] {
        let newTask = GoatQuickAction(
            type: newTaskType, title: GoatL10n.sourceText("New task", ko: "새 작업", locale: locale),
            symbol: "square.and.pencil", href: newTaskHref
        )
        return [newTask] + recents.prefix(maxRecentThreads).compactMap { recent in
            guard let href = threadHref(recent) else { return nil }
            let title = recent.title.trimmingCharacters(in: .whitespacesAndNewlines)
            return GoatQuickAction(
                type: threadType, title: title.isEmpty ? MobileFeatureL10n.string(.threadsUntitled, locale: locale) : title,
                symbol: "text.bubble", href: href
            )
        }
    }

    /// Quick actions outlive app updates, so only the two destinations they can hold are followed.
    static func link(href: String) -> GoatDeepLink? {
        guard !href.contains("?"), !href.contains("#") else { return nil }
        guard let link = GoatDeepLink.parse(path: href) else { return nil }
        switch link {
        case .route(.newTaskProject) where href == newTaskHref: return link
        case .detail(.thread(.existing)) where href.hasPrefix("/threads/") && href.split(separator: "/", omittingEmptySubsequences: false).count == 4:
            return link
        default: return nil
        }
    }

    private static func threadHref(_ thread: GoatRecentThread) -> String? {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-_.~")
        guard let environment = thread.environmentID.addingPercentEncoding(withAllowedCharacters: allowed),
              let id = thread.threadID.addingPercentEncoding(withAllowedCharacters: allowed) else { return nil }
        let href = "/threads/\(environment)/\(id)"
        return link(href: href) == nil ? nil : href
    }
}

/// The recent threads, kept across launches.
@MainActor
final class GoatRecentThreadStore {
    static let shared = GoatRecentThreadStore(defaults: .standard)
    static let key = "goat.quick-actions.recent-threads.v1"

    private let defaults: UserDefaults

    init(defaults: UserDefaults) { self.defaults = defaults }

    var recents: [GoatRecentThread] {
        get { defaults.data(forKey: Self.key).flatMap { try? JSONDecoder().decode([GoatRecentThread].self, from: $0) } ?? [] }
        set {
            guard newValue != recents else { return }
            if newValue.isEmpty { defaults.removeObject(forKey: Self.key) } else { defaults.set(try? JSONEncoder().encode(newValue), forKey: Self.key) }
        }
    }
}

/// Keeps what the Home Screen shows of the app current: its quick actions and the Subscription usage widget.
struct GoatHomeScreenSync: ViewModifier {
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    let workspace: WorkspaceViewModel
    var store: GoatRecentThreadStore = .shared

    func body(content: Content) -> some View {
        content
            .onChange(of: workspace.selectedThreadRef, initial: true) { _, ref in
                if let ref { Self.record(ref, workspace: workspace, store: store) }
                publishQuickActions()
            }
            .onChange(of: workspace.machines.map(\.id)) { _, _ in publishQuickActions() }
            .onChange(of: locale) { _, _ in publishQuickActions() }
            .onChange(of: scenePhase) { _, phase in
                guard phase == .background else { return }
                publishQuickActions()
                publishUsageWidget()
            }
    }

    static func record(_ ref: GoatThreadRef, workspace: WorkspaceViewModel, store: GoatRecentThreadStore) {
        let environment = ref.environmentId.isEmpty ? HostScopedThreadID.environmentID(from: ref.threadId) ?? "" : ref.environmentId
        store.recents = GoatQuickActions.recording(
            GoatRecentThread(environmentID: environment, threadID: ref.threadId, title: title(of: ref.threadId, on: environment, in: workspace) ?? ""),
            in: store.recents
        )
    }

    /// Reconciles only against a loaded fleet, so a cold start does not forget every thread.
    static func quickActions(workspace: WorkspaceViewModel, store: GoatRecentThreadStore, locale: Locale) -> [GoatQuickAction] {
        if workspace.loadPhase == .loaded {
            store.recents = GoatQuickActions.reconciled(
                store.recents, pairedEnvironmentIDs: Set(workspace.machines.map(\.id)),
                title: { title(of: $0.threadID, on: $0.environmentID, in: workspace) }
            )
        }
        return GoatQuickActions.actions(recents: store.recents, locale: locale)
    }

    private static func title(of threadID: String, on environmentID: String, in workspace: WorkspaceViewModel) -> String? {
        workspace.threads.first { $0.id == threadID && ($0.machineID.isEmpty || $0.machineID == environmentID) }?.title
    }

    private func publishQuickActions() {
        let actions = Self.quickActions(workspace: workspace, store: store, locale: locale)
        #if canImport(UIKit) && os(iOS)
        GoatQuickActionCenter.publish(actions)
        #else
        _ = actions
        #endif
    }

    private func publishUsageWidget() {
        guard let publisher = AppGroupUsageWidgetPublisher.live else { return }
        let client = workspace.client
        let hasNoMachines = workspace.loadPhase == .loaded && workspace.machines.isEmpty
        Task.detached(priority: .utility) {
            if hasNoMachines { return publisher.clear() }
            guard let live = try? await mobileLiveClient(client) else { return }
            publisher.publish(environments: live.lastKnownUsageLimitRecords(), now: Date())
        }
    }
}

#if canImport(UIKit) && os(iOS)
@MainActor
enum GoatQuickActionCenter {
    static func publish(_ actions: [GoatQuickAction]) {
        let items = actions.map { action in
            UIApplicationShortcutItem(
                type: action.type, localizedTitle: action.title, localizedSubtitle: nil,
                icon: UIApplicationShortcutIcon(systemImageName: action.symbol),
                userInfo: [GoatQuickActions.hrefKey: action.href as NSString]
            )
        }
        if UIApplication.shared.shortcutItems != items { UIApplication.shared.shortcutItems = items }
    }

    /// Hands the action to the app root as a pending link, which also covers a launch that has no root yet.
    @discardableResult
    static func open(_ item: UIApplicationShortcutItem) -> Bool {
        guard let href = item.userInfo?[GoatQuickActions.hrefKey] as? String,
              let link = GoatQuickActions.link(href: href) else { return false }
        PendingNotificationDeepLinkStore.shared.store(link)
        return true
    }
}

/// UIKit sends a quick action to the scene, when it connects and while the app runs. SwiftUI keeps managing the window and
/// its links.
final class GoatQuickActionSceneDelegate: NSObject, UIWindowSceneDelegate {
    /// Every launch comes through here. A window that iOS restores never asks the app delegate for a configuration again.
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        if let shortcutItem = connectionOptions.shortcutItem { GoatQuickActionCenter.open(shortcutItem) }
    }

    func windowScene(
        _ windowScene: UIWindowScene, performActionFor shortcutItem: UIApplicationShortcutItem, completionHandler: @escaping (Bool) -> Void
    ) {
        completionHandler(GoatQuickActionCenter.open(shortcutItem))
    }
}
#endif
