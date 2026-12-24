import Foundation
import Observation

@Observable
@MainActor
public final class CloudWorkspacesViewModel {
    public let accountClient: any CloudAccountClient
    public let runClient: any CloudRunClient
    public let now: @Sendable () -> Int64

    public private(set) var account: CloudAccountSnapshot
    public private(set) var runs: [CloudRunCard] = []
    public private(set) var busyNodeID: String?
    public private(set) var linkAlert: UserVisibleAlert?
    @ObservationIgnored public var onMachineConnected: (@MainActor () async -> Void)?

    @ObservationIgnored private let openURL: @MainActor (URL) async -> Bool

    private var inputs: [CloudRunProjectionInput] = []
    private var generation: UInt64 = 0
    private var approvalDeadline: (requestID: String, at: Int64)?
    private var approvalInFlight = false

    public init(
        accountClient: any CloudAccountClient,
        runClient: any CloudRunClient,
        now: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) },
        openURL: @escaping @MainActor (URL) async -> Bool = { await SettingsExternalURL.open($0) }
    ) {
        self.accountClient = accountClient
        self.runClient = runClient
        self.now = now
        self.openURL = openURL
        self.account = .signedOut
    }

    public var accountError: String? { account.error }

    public func refresh() async {
        generation &+= 1
        let token = generation
        do {
            let snapshot = try await accountClient.loadSnapshot()
            guard token == generation else { return }
            apply(snapshot)
        } catch {
            guard token == generation else { return }
            failAccount(error)
        }
        do {
            let loaded = try await runClient.loadRuns()
            guard token == generation else { return }
            inputs = loaded
            runs = loaded.compactMap(presentCloudRunCard)
        } catch {
            guard token == generation else { return }
        }
    }

    public func startGoogleSignIn() async {
        if !account.hasAccount {
            var opening = account
            opening.status = .signingIn
            opening.browserSignIn = .inBrowser
            opening.error = nil
            account = opening
        }
        await performAccount { try await self.accountClient.startGoogleSignIn() }
    }

    public func continueBrowserSignIn() async {
        await performAccount { try await self.accountClient.continueBrowserSignIn() }
    }

    public func cancelBrowserSignIn() async {
        await performAccount { try await self.accountClient.cancelBrowserSignIn() }
    }

    public func startAppleSignIn() async {
        await performAccount { try await self.accountClient.startAppleSignIn() }
    }

    public func requestMachineApproval(nodeID: String) async {
        guard let machine = account.machines.first(where: { $0.nodeId == nodeID }),
              isCloudMachineConnectEnabled(machine, busyNodeID: busyNodeID) else { return }
        busyNodeID = nodeID
        defer { self.busyNodeID = nil }
        await performAccount { try await self.accountClient.requestMachineApproval(nodeId: nodeID) }
    }

    public func signOut() async {
        await performAccount { try await self.accountClient.signOut() }
    }

    /// Opens the web page about deleting an account, which someone without a paired computer can reach from the card.
    public func openAccountDeletion() async {
        let url = CloudAccountCopy.deleteAccountURL
        account.error = await openURL(url) ? nil : "\(CloudRunCopy.couldNotOpenLink): \(url.absoluteString)"
    }

    public func retry(threadID: String) async {
        guard let card = runs.first(where: { $0.id == threadID }), card.canRetry, let runID = card.runId else { return }
        generation &+= 1
        let token = generation
        do {
            let updated = try await runClient.retry(threadId: threadID, runId: runID)
            guard token == generation else { return }
            if let index = inputs.firstIndex(where: { $0.id == updated.id }) {
                inputs[index] = updated
            } else {
                inputs.append(updated)
            }
            runs = inputs.compactMap(presentCloudRunCard)
        } catch {
            guard token == generation else { return }
        }
    }

    public func openCloudLink(_ raw: String) async {
        guard let safe = safeCloudRunURL(raw), let url = URL(string: safe) else { return }
        let opened = await runClient.open(url: url)
        if !opened {
            linkAlert = UserVisibleAlert(title: CloudRunCopy.couldNotOpenLink, message: CloudRunCopy.couldNotOpenLinkBody)
        }
    }

    public func dismissLinkAlert() {
        linkAlert = nil
    }

    // RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:193-260
    public var approvalPollID: String? {
        guard account.status == .awaitingApproval, let pending = account.pendingApproval,
              account.machines.contains(where: { $0.nodeId == pending.nodeId }) else { return nil }
        return pending.requestId
    }

    public func pollApprovalOnce() async {
        guard !approvalInFlight, let requestID = approvalPollID,
              let pending = account.pendingApproval else { return }
        if approvalDeadline?.requestID != requestID {
            var firstPoll = pending
            firstPoll.startedAtMs = now()
            approvalDeadline = (requestID, cloudApprovalDeadlineMs(firstPoll))
        }
        approvalInFlight = true
        defer { approvalInFlight = false }
        let token = generation
        if let deadline = approvalDeadline, now() >= deadline.at {
            do {
                let restored = try await accountClient.loadSnapshot()
                guard token == generation, approvalPollID == requestID, !Task.isCancelled else { return }
                apply(restored)
            } catch {
                guard token == generation, approvalPollID == requestID, !Task.isCancelled else { return }
            }
            var copy = account
            copy.pendingApproval = nil
            copy.status = copy.hasAccount ? .signedIn : .signedOut
            copy.error = CloudAccountCopy.approvalExpired
            account = copy
            return
        }
        do {
            let snapshot = try await accountClient.completeApprovedMachineConnection(nodeId: pending.nodeId)
            guard token == generation, approvalPollID == requestID, !Task.isCancelled else { return }
            if let snapshot {
                apply(snapshot)
                await onMachineConnected?()
            }
        } catch {
            guard token == generation, approvalPollID == requestID, !Task.isCancelled else { return }
            failAccount(error)
        }
    }

    public func reconcileApprovalExpiry() {
        guard let pending = account.pendingApproval, let deadline = approvalDeadline,
              deadline.requestID == pending.requestId, now() >= deadline.at else { return }
        var copy = account
        copy.pendingApproval = nil
        copy.status = copy.hasAccount ? .signedIn : .signedOut
        copy.error = CloudAccountCopy.approvalExpired
        account = copy
    }

    private func performAccount(_ operation: () async throws -> CloudAccountSnapshot) async {
        generation &+= 1
        let token = generation
        do {
            let snapshot = try await operation()
            guard token == generation else { return }
            apply(snapshot)
        } catch is CancellationError {
            guard token == generation else { return }
            resetTransientSignInState()
        } catch {
            guard token == generation else { return }
            failAccount(error)
        }
    }

    private func resetTransientSignInState() {
        var copy = account
        if copy.status == .signingIn {
            copy.status = copy.hasAccount ? .signedIn : .signedOut
        }
        copy.browserSignIn = .none
        copy.error = nil
        account = copy
    }

    private func apply(_ snapshot: CloudAccountSnapshot) {
        var copy = snapshot
        if let error = copy.error {
            copy.error = sanitizeCloudAccountError(error)
        }
        account = copy
    }

    private func failAccount(_ error: any Error) {
        var copy = account
        if copy.status == .signingIn {
            copy.status = copy.hasAccount ? .signedIn : .signedOut
        }
        copy.browserSignIn = .none
        let message = (error as? any LocalizedError)?.errorDescription ?? error.localizedDescription
        copy.error = sanitizeCloudAccountError(message)
        account = copy
    }
}
