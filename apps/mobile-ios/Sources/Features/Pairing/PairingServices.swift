import Foundation

/// What Add Environment is for (RN connectHubIntent.ts:4-16).
public enum ConnectHubIntent: String, Sendable, Equatable {
    case hub
    case changeHub
    case addServer
    case addRoute

    public static func resolve(requested: ConnectHubIntent?, routeFor: String?, savedEnvironmentCount: Int) -> ConnectHubIntent {
        if routeFor != nil { return .addRoute }
        if let requested, requested != .addRoute { return requested }
        // Replacing the current computer has to be asked for. Nothing else may remove it.
        return savedEnvironmentCount == 0 ? .hub : .addServer
    }
}

/// Route parameters of Settings › Add Environment and the Pair / Connections form sheets
/// (RN connectionsNewRouteHelpers.ts:15-28).
public struct AddEnvironmentRoute: Sendable, Equatable {
    public var intent: ConnectHubIntent?
    public var routeFor: String?
    public var replaceEnvironmentId: String?
    /// `goat2://pair?pen=…` delivered by the OS camera; shown as a confirm card before anything dials.
    public var penDeepLink: String?

    public init(intent: ConnectHubIntent? = nil, routeFor: String? = nil, replaceEnvironmentId: String? = nil, penDeepLink: String? = nil) {
        self.intent = intent
        self.routeFor = routeFor
        self.replaceEnvironmentId = replaceEnvironmentId
        self.penDeepLink = penDeepLink
    }
}

/// Pen pairing progress (packages/pen-protocol/src/client/pairingFlow.ts:98-113).
public enum PenPairingView: Sendable, Equatable {
    case dialling(replacing: Bool)
    case requesting
    case code(String)
    case checking
    case paired(machineNodeId: String?)
    case refused(reason: String)
    case notPaired(reason: String)
    case notConfirmed
    case connectOnce
    case pendingUnresolved(nodeId: String)
    case discarded
    case superseded
    case replacementPending

    /// Dialling, requesting, showing the code or checking: other pairing actions wait (ConnectionsNewRouteScreen.tsx:218-223).
    public var isActive: Bool {
        switch self {
        case .dialling, .requesting, .code, .checking: return true
        default: return false
        }
    }
}

public enum PenDecodeCode: String, Sendable, Equatable {
    case expired
    case relayNotAllowed
    case version
    case link
    case corrupt
}

/// Failures a Pen pairing service reports. `message` carries a fixed string written by the service, never input.
public enum PenPairingFailure: Error, Sendable, Equatable {
    case busy
    case decode(PenDecodeCode)
    case relayListMissing
    case message(String)
}

public enum PenIdentityOutcome: String, Sendable, Equatable {
    case completed
    case pending
    case refused
}

public enum PenIdentityState: String, Sendable, Equatable {
    case idle
    case identifying
    case completed
    case pending
    case refused
}

public struct PenPairedMachine: Identifiable, Sendable, Equatable {
    public let nodeId: String
    public let label: String?
    public let environmentId: String?
    public let relayCount: Int
    public let refused: Bool
    /// The machine's Pen keys as this phone saved them. `nodeId` names the row and may be the environment id.
    public let penNodeID: String?
    public let noisePubB64: String?

    public var id: String { nodeId }

    public init(
        nodeId: String, label: String?, environmentId: String?, relayCount: Int, refused: Bool = false,
        penNodeID: String? = nil, noisePubB64: String? = nil
    ) {
        self.penNodeID = penNodeID
        self.noisePubB64 = noisePubB64
        self.nodeId = nodeId
        self.label = label
        self.environmentId = environmentId
        self.relayCount = relayCount
        self.refused = refused
    }
}

/// The phone side of Pen pairing (RN connection/penPairing.ts). The 6-digit code is only displayed and
/// compared on the phone; approval happens on GOAT Desktop.
@MainActor
public protocol PenPairingService: AnyObject {
    func pair(payload: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView?
    func pair(payload: String, context: PenPairingContext, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView?
    func resume(nodeId: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView?
    func cancelActivePairing(discardPending: Bool) async
    func discardPending(nodeId: String?) async
    func identified() async throws -> PenIdentityOutcome?
    func pairedMachines() async throws -> [PenPairedMachine]
    func pendingNodeIds() async -> [String]
    /// Finishes naming machines paired before their identity completed (RN recoverMachineIdentities).
    func recoverMachineIdentities() async throws
    /// The machine an invite names (first direct address, else node id). Throws for an invalid invite.
    func inspectInvite(payload: String) async throws -> String
}

public extension PenPairingService {
    func pair(payload: String, context: PenPairingContext, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? {
        try await pair(payload: payload, onView: onView)
    }
}

/// The workspace calls Add Environment needs (machines, removal).
@MainActor
public protocol PairingClient: AnyObject {
    func loadMachines() async throws -> [MachineSummary]
    func removeMachine(id: String) async throws
}

public enum CameraPermissionState: String, Sendable, Equatable {
    case undetermined
    case granted
    case denied
    case restricted
}

public struct CameraPermissionResult: Sendable, Equatable {
    public let granted: Bool
    public let canAskAgain: Bool

    public init(granted: Bool, canAskAgain: Bool) {
        self.granted = granted
        self.canAskAgain = canAskAgain
    }
}

@MainActor
public protocol PairingCameraAccess: AnyObject {
    var isCameraAvailable: Bool { get }
    func currentStatus() -> CameraPermissionState
    func requestAccess() async -> CameraPermissionResult
}

public enum PairingClipboardResult: Sendable, Equatable {
    case text(String)
    /// The person did not allow the paste.
    case notPasted
    case failed
}

@MainActor
public protocol PairingClipboard: AnyObject {
    func readText() async -> PairingClipboardResult
}

/// The saved hub (RN useStoredHubEnvironment / hubEnvironment.ts).
@MainActor
public protocol PairingHubStore: AnyObject {
    func storedHubId() async throws -> String?
    func remember(intent: ConnectHubIntent, pairedEnvironmentId: String) async throws
    /// Labels of machines reached only through this hub (RN hub-dependents.ts).
    func dependentLabels(hubEnvironmentId: String) -> [String]
}

/// Outcome of lane 12C's approval QR classifier (`classifyQrApprovalScan`), which Add Environment does not compute.
/// Expired and invalid approval QRs show RN's fixed copy (pairingErrorCopy.ts:33-38).
public enum PairingApprovalScan: Sendable, Equatable {
    public enum Target: Sendable, Equatable {
        case mesh
        case web
    }

    case approval
    case notApprovalQR
    case expired(Target)
    case invalid
}

/// Everything Add Environment talks to besides the workspace client.
@MainActor
public struct PairingServices {
    public var pen: any PenPairingService
    public var approvalScan: @Sendable (String) -> PairingApprovalScan
    public var camera: any PairingCameraAccess
    public var clipboard: any PairingClipboard
    public var hubStore: any PairingHubStore
    public var isNetworkOffline: @MainActor () -> Bool
    /// Alert permission for the page's notification card. Nil where the system has none.
    public var notifications: (any LocalNotificationControlling)?
    /// The node ID inside a Pen invite. Nothing is dialled to read it.
    public var inviteNodeID: @MainActor (String) throws -> String
    /// The Noise key inside the same invite.
    var inviteNoisePub: @MainActor (String) -> String? = PairingRouteCheck.noisePub

    public init(
        pen: any PenPairingService,
        approvalScan: @escaping @Sendable (String) -> PairingApprovalScan,
        camera: any PairingCameraAccess,
        clipboard: any PairingClipboard,
        hubStore: any PairingHubStore,
        isNetworkOffline: @escaping @MainActor () -> Bool,
        notifications: (any LocalNotificationControlling)? = nil,
        inviteNodeID: @escaping @MainActor (String) throws -> String = PairingRouteCheck.nodeID
    ) {
        self.pen = pen
        self.approvalScan = approvalScan
        self.camera = camera
        self.clipboard = clipboard
        self.hubStore = hubStore
        self.isNetworkOffline = isNetworkOffline
        self.notifications = notifications
        self.inviteNodeID = inviteNodeID
    }

    /// Shipping defaults: the system camera, clipboard and network path; Pen pairing and the hub store fail closed
    /// until the core exposes them. Wiring: the trunk keeper replaces `approvalScan` with 12C's classifier.
    public static func system() -> PairingServices {
        PairingServices(
            pen: UnattachedPenPairingService(),
            approvalScan: PairingApprovalScan.live,
            camera: SystemPairingCameraAccess(),
            clipboard: SystemPairingClipboard(),
            hubStore: UnattachedPairingHubStore(),
            isNetworkOffline: PairingNetworkMonitor.shared.isOffline,
            notifications: notificationCenter()
        )
    }

    /// The phone's notification center, for both ways to build the shipping services. Tests put a double here.
    static var notificationCenter: @MainActor () -> (any LocalNotificationControlling)? = {
        #if os(iOS)
        // It stops a process that is not an app, such as a unit test runner.
        guard Bundle.main.bundleURL.pathExtension == "app" else { return nil }
        return SystemLocalNotificationCenter()
        #else
        return nil
        #endif
    }
}

extension PairingApprovalScan {
    /// Live QR approval classifier wired to `classifyQrApprovalScan`.
    public static let live: @Sendable (String) -> PairingApprovalScan = { raw in
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        switch classifyQrApprovalScan(raw, nowMs: nowMs) {
        case .approval:
            return .approval
        case .expired(let target, _, _):
            return .expired(target == .meshJoin ? .mesh : .web)
        case .invalid:
            return .invalid
        case .notApprovalQR:
            return .notApprovalQR
        }
    }

    /// Placeholder classifier kept for unit tests that explicitly isolate Add Environment from QR approval.
    public static let notWired: @Sendable (String) -> PairingApprovalScan = { _ in .notApprovalQR }
}

/// Fails closed: no Pen pairing until the core binding exposes it.
@MainActor
public final class UnattachedPenPairingService: PenPairingService {
    public init() {}
    private var failure: PenPairingFailure { .message(GoatCoreError.coreBindingNotAttached(operation: "penPairing").localizedDescription) }
    public func pair(payload: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? { throw failure }
    public func resume(nodeId: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? { throw failure }
    public func cancelActivePairing(discardPending: Bool) async {}
    public func discardPending(nodeId: String?) async {}
    public func identified() async throws -> PenIdentityOutcome? { throw failure }
    public func pairedMachines() async throws -> [PenPairedMachine] { [] }
    public func pendingNodeIds() async -> [String] { [] }
    public func recoverMachineIdentities() async throws { throw failure }
    public func inspectInvite(payload: String) async throws -> String { throw failure }
}

/// Fails closed: no hub is saved until the core binding stores one.
@MainActor
public final class UnattachedPairingHubStore: PairingHubStore {
    public init() {}
    public func storedHubId() async throws -> String? { nil }
    public func remember(intent: ConnectHubIntent, pairedEnvironmentId: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "rememberHub")
    }
    public func dependentLabels(hubEnvironmentId: String) -> [String] { [] }
}

/// Adapts the workspace client to the calls Add Environment makes.
@MainActor
public final class GoatCorePairingClient: PairingClient {
    private let client: any GoatCoreClientProtocol

    public init(_ client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func loadMachines() async throws -> [MachineSummary] {
        try await client.loadWorkspaceSnapshot().machines
    }

    public func removeMachine(id: String) async throws {
        _ = try await client.removeMachine(id: id)
    }
}
