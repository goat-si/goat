import Foundation

/// RN `deriveHomeEmptyState` (`home-empty-state.ts:31-117`) for a list with no threads at all.
public struct ThreadsEmptyState: Equatable, Sendable {
    public enum Action: Equatable, Sendable {
        /// "Scan QR code": pair a machine.
        case pair
        case retry
        case newThread
        /// "Change hub" (RN `manage-machines`, `HomeScreen.tsx:843-845`).
        case manageMachines
    }

    public let title: String
    public let detail: String
    public let action: Action?
    public let showsSkeleton: Bool

    public var actionTitle: String? {
        localizedActionTitle(locale: GoatL10n.activeLocale)
    }

    public func localizedActionTitle(locale: Locale) -> String? {
        switch action {
        case .pair: return GoatL10n.string(.adaptiveScanQrCode, locale: locale)
        case .retry: return GoatL10n.string(.actionRetry, locale: locale)
        case .newThread: return GoatL10n.string(.actionNewThread, locale: locale)
        case .manageMachines: return GoatL10n.sourceText("Change hub", locale: locale)
        case nil: return nil
        }
    }

    public var actionSymbol: String? {
        switch action {
        case .pair: return "qrcode.viewfinder"
        case .retry: return "arrow.clockwise"
        case .newThread: return "square.and.pencil"
        case .manageMachines: return "plus"
        case nil: return nil
        }
    }

    /// Native has no project list, so RN's "No projects found" cannot be told apart from "No threads yet".
    /// `clientUnsupported` is RN's `connectionState === "unsupported"`; no native client reports it yet.
    public static func derive(
        loadState: WorkspaceLoadState,
        clientUnsupported: Bool = false,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadsEmptyState {
        if clientUnsupported {
            return ThreadsEmptyState(
                title: GoatL10n.sourceText("Client not supported", locale: locale),
                detail: GoatL10n.sourceText("Update GOAT Mobile or GOAT Desktop so both use a compatible version.", locale: locale),
                action: .manageMachines,
                showsSkeleton: false
            )
        }
        switch loadState {
        case .idle, .loading:
            return ThreadsEmptyState(
                title: GoatL10n.sourceText("Loading environments", locale: locale),
                detail: GoatL10n.sourceText("Checking saved environments on this device.", locale: locale),
                action: nil,
                showsSkeleton: true
            )
        case .failed(let message):
            let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
            return ThreadsEmptyState(
                title: GoatL10n.sourceText("Environment unavailable", locale: locale),
                detail: trimmed.isEmpty
                    ? GoatL10n.sourceText("The saved environment is offline. Check the URL or start the environment, then retry.", locale: locale)
                    : trimmed,
                action: .retry,
                showsSkeleton: false
            )
        case .loaded(let snapshot):
            guard !snapshot.machines.isEmpty else {
                return ThreadsEmptyState(
                    title: GoatL10n.string(.adaptiveConnectHubTitle, locale: locale),
                    detail: GoatL10n.string(.adaptiveConnectHubDetail, locale: locale),
                    action: .pair,
                    showsSkeleton: false
                )
            }
            let hasReadyEnvironment = snapshot.machines.contains { $0.status == .online || $0.status == .degraded }
            // RN `isWorkspaceCatalogPending` (`home-empty-state.ts:91-99`): machines still connecting.
            if !hasReadyEnvironment && snapshot.machines.contains(where: { $0.status == .connecting }) {
                return ThreadsEmptyState(
                    title: GoatL10n.sourceText("Connecting to environment", locale: locale),
                    detail: GoatL10n.sourceText("Loading projects and threads from the saved environment.", locale: locale),
                    action: nil,
                    showsSkeleton: true
                )
            }
            // Nobody has answered, so there may be threads.
            guard hasReadyEnvironment else {
                return ThreadsEmptyState(
                    title: GoatL10n.sourceText("Your machines are offline", locale: locale),
                    detail: GoatL10n.sourceText("Threads appear once a machine is connected.", locale: locale),
                    action: .retry,
                    showsSkeleton: false
                )
            }
            return ThreadsEmptyState(
                title: GoatL10n.string(.threadsEmpty, locale: locale),
                detail: GoatL10n.sourceText("Start a thread and an agent gets to work on one of your machines.", locale: locale),
                action: .newThread,
                showsSkeleton: false
            )
        }
    }
}

extension ThreadsEmptyState {
    static func mismatch(computer: String, side: HostProtocolMismatch, locale: Locale) -> ThreadsEmptyState {
        ThreadsEmptyState(
            title: side.title(computer: computer, locale: locale), detail: side.detail(computer: computer, locale: locale),
            action: side == .updateComputer ? .manageMachines : nil, showsSkeleton: false
        )
    }
}

/// RN `v2ListEmpty` (`HomeScreen.tsx:947-990`): threads exist but none is listed in this scope.
public struct ThreadsListEmptyState: Equatable, Sendable {
    public let title: String
    public let detail: String
    public let offersNewThread: Bool

    public static func derive(
        query: String,
        pagingFailed: Bool = false,
        searchPending: Bool,
        searchFailed: Bool,
        projectTitle: String?,
        machineLabel: String?,
        isMachineAway: Bool = false,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadsListEmptyState? {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            // A failed search page leaves only the "Load failed · Retry" footer.
            if pagingFailed { return nil }
            if searchPending {
                return ThreadsListEmptyState(
                    title: GoatL10n.sourceText("Searching thread messages…", locale: locale),
                    detail: GoatL10n.sourceText("Looking for \"\(query)\" in messages.", locale: locale),
                    offersNewThread: false
                )
            }
            if searchFailed {
                return ThreadsListEmptyState(
                    title: GoatL10n.sourceText("Search failed", locale: locale),
                    detail: GoatL10n.sourceText("Couldn't search messages for \"\(query)\". Change the search to try again.", locale: locale),
                    offersNewThread: false
                )
            }
            return ThreadsListEmptyState(
                title: GoatL10n.string(.paletteNoResults, locale: locale),
                detail: GoatL10n.sourceText("No threads matching \"\(query)\".", locale: locale),
                offersNewThread: false
            )
        }
        if let projectTitle {
            return ThreadsListEmptyState(
                title: GoatL10n.sourceText("No threads in \(projectTitle)", locale: locale),
                detail: GoatL10n.sourceText("Choose another project or create a new task.", locale: locale),
                offersNewThread: false
            )
        }
        if let machineLabel, isMachineAway {
            return ThreadsListEmptyState(
                title: GoatL10n.sourceText("\(machineLabel) is offline", locale: locale),
                detail: GoatL10n.sourceText("Its threads appear once it is connected.", locale: locale),
                offersNewThread: false
            )
        }
        if let machineLabel {
            return ThreadsListEmptyState(
                title: GoatL10n.sourceText("No threads in \(machineLabel)", locale: locale),
                detail: GoatL10n.sourceText("Choose another environment or create a new task.", locale: locale),
                offersNewThread: false
            )
        }
        return ThreadsListEmptyState(
            title: GoatL10n.string(.threadsEmpty, locale: locale),
            detail: GoatL10n.sourceText("Start a thread and an agent gets to work on one of your machines.", locale: locale),
            offersNewThread: true
        )
    }
}
