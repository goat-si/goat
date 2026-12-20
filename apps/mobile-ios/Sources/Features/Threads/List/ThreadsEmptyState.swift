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
        switch action {
        case .pair: return "Scan QR code"
        case .retry: return "Retry"
        case .newThread: return "New thread"
        case .manageMachines: return "Change hub"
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
    public static func derive(loadState: WorkspaceLoadState, clientUnsupported: Bool = false) -> ThreadsEmptyState {
        if clientUnsupported {
            return ThreadsEmptyState(
                title: "Client not supported",
                detail: "Update GOAT Mobile or GOAT Desktop so both use a compatible version.",
                action: .manageMachines,
                showsSkeleton: false
            )
        }
        switch loadState {
        case .idle, .loading:
            return ThreadsEmptyState(
                title: "Loading environments",
                detail: "Checking saved environments on this device.",
                action: nil,
                showsSkeleton: true
            )
        case .failed(let message):
            let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
            return ThreadsEmptyState(
                title: "Environment unavailable",
                detail: trimmed.isEmpty
                    ? "The saved environment is offline. Check the URL or start the environment, then retry."
                    : trimmed,
                action: .retry,
                showsSkeleton: false
            )
        case .loaded(let snapshot):
            guard !snapshot.machines.isEmpty else {
                return ThreadsEmptyState(
                    title: "Connect your hub",
                    detail: "Scan the QR code your hub shows to see its sessions here.",
                    action: .pair,
                    showsSkeleton: false
                )
            }
            let hasReadyEnvironment = snapshot.machines.contains { $0.status == .online || $0.status == .degraded }
            // RN `isWorkspaceCatalogPending` (`home-empty-state.ts:91-99`): machines still connecting.
            if !hasReadyEnvironment && snapshot.machines.contains(where: { $0.status == .connecting }) {
                return ThreadsEmptyState(
                    title: "Connecting to environment",
                    detail: "Loading projects and threads from the saved environment.",
                    action: nil,
                    showsSkeleton: true
                )
            }
            return ThreadsEmptyState(
                title: "No threads yet",
                detail: "Start a thread and an agent gets to work on one of your machines.",
                action: hasReadyEnvironment ? .newThread : .retry,
                showsSkeleton: false
            )
        }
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
        machineLabel: String?
    ) -> ThreadsListEmptyState? {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            // A failed search page leaves only the "Load failed · Retry" footer.
            if pagingFailed { return nil }
            if searchPending {
                return ThreadsListEmptyState(
                    title: "Searching thread messages…",
                    detail: "Looking for \"\(query)\" in messages.",
                    offersNewThread: false
                )
            }
            if searchFailed {
                return ThreadsListEmptyState(
                    title: "Search failed",
                    detail: "Couldn't search messages for \"\(query)\". Change the search to try again.",
                    offersNewThread: false
                )
            }
            return ThreadsListEmptyState(
                title: "No results",
                detail: "No threads matching \"\(query)\".",
                offersNewThread: false
            )
        }
        if let projectTitle {
            return ThreadsListEmptyState(
                title: "No threads in \(projectTitle)",
                detail: "Choose another project or create a new task.",
                offersNewThread: false
            )
        }
        if let machineLabel {
            return ThreadsListEmptyState(
                title: "No threads in \(machineLabel)",
                detail: "Choose another environment or create a new task.",
                offersNewThread: false
            )
        }
        return ThreadsListEmptyState(
            title: "No threads yet",
            detail: "Start a thread and an agent gets to work on one of your machines.",
            offersNewThread: true
        )
    }
}
