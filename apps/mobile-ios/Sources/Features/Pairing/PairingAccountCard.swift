import Foundation

/// A client that serves the GOAT account calls behind the account card on the pairing page (RN
/// `MobileAccountSignInCard`, mounted at ConnectionsNewRouteScreen.tsx:900). Only such a client gets the card: the
/// preview client serves them through lane 12C's `PreviewCloudAccountClient`; the live client gets the card when its
/// `LiveCloudAccountClient` lands.
public protocol GoatCloudAccountProviding {
    func makeCloudAccountClient() -> any CloudAccountClient
}

/// Sign in with Apple needs the app's Sign in with Apple entitlement, an owner and release decision not taken yet.
/// Until it is, no snapshot offers the Apple button and an Apple sign-in never reaches the client.
public enum PairingAppleSignIn {
    public static let entitled = false
}

/// Applies `PairingAppleSignIn.entitled` to every snapshot the card sees.
struct AppleGatedCloudAccountClient: CloudAccountClient {
    let base: any CloudAccountClient
    let appleEntitled: Bool

    private func gated(_ snapshot: CloudAccountSnapshot) -> CloudAccountSnapshot {
        var snapshot = snapshot
        snapshot.supportsAppleSignIn = snapshot.supportsAppleSignIn && appleEntitled
        return snapshot
    }

    func loadSnapshot() async throws -> CloudAccountSnapshot { gated(try await base.loadSnapshot()) }
    func startGoogleSignIn() async throws -> CloudAccountSnapshot { gated(try await base.startGoogleSignIn()) }
    func continueBrowserSignIn() async throws -> CloudAccountSnapshot { gated(try await base.continueBrowserSignIn()) }
    func cancelBrowserSignIn() async throws -> CloudAccountSnapshot { gated(try await base.cancelBrowserSignIn()) }
    func startAppleSignIn() async throws -> CloudAccountSnapshot {
        guard appleEntitled else { return gated(try await base.loadSnapshot()) }
        return gated(try await base.startAppleSignIn())
    }
    func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot {
        gated(try await base.requestMachineApproval(nodeId: nodeId))
    }
    func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? {
        try await base.completeApprovedMachineConnection(nodeId: nodeId).map(gated)
    }
    func signOut() async throws -> CloudAccountSnapshot { gated(try await base.signOut()) }
}

/// The account card shows no cloud runs (RN's card has none), so its model loads none.
struct PairingPageCloudRuns: CloudRunClient {
    func loadRuns() async throws -> [CloudRunProjectionInput] { [] }
    func retry(threadId: String, runId: String) async throws -> CloudRunProjectionInput {
        throw GoatCoreError.rpcFailure(message: "The pairing page lists no cloud runs.")
    }
    func open(url: URL) async -> Bool { false }
}

enum PairingAccountCard {
    /// The card's model for a client that serves the account calls, else nil (no card).
    @MainActor
    static func model(for client: (any CloudAccountClient)?, appleEntitled: Bool = PairingAppleSignIn.entitled) -> CloudWorkspacesViewModel? {
        guard let client else { return nil }
        return CloudWorkspacesViewModel(
            accountClient: AppleGatedCloudAccountClient(base: client, appleEntitled: appleEntitled),
            runClient: PairingPageCloudRuns()
        )
    }
}

extension PreviewGoatCoreClient: GoatCloudAccountProviding {
    public func makeCloudAccountClient() -> any CloudAccountClient { PreviewCloudAccountClient() }
}
