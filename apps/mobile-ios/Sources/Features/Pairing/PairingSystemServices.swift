import Foundation
import Network
#if canImport(AVFoundation)
@preconcurrency import AVFoundation
#endif
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Camera permission through AVFoundation. Reading the status never prompts; only `requestAccess` does
/// (RN asks on the scanner tap, ConnectionsNewRouteScreen.tsx:665-683).
@MainActor
public final class SystemPairingCameraAccess: PairingCameraAccess {
    public init() {}

    public var isCameraAvailable: Bool {
        #if canImport(AVFoundation) && os(iOS)
        // Without NSCameraUsageDescription iOS terminates the app on access, so the card offers paste instead.
        return LiveQRScannerView.hasCameraUsageDescription() && AVCaptureDevice.default(for: .video) != nil
        #else
        return false
        #endif
    }

    public func currentStatus() -> CameraPermissionState {
        #if canImport(AVFoundation)
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: return .granted
        case .denied: return .denied
        case .restricted: return .restricted
        case .notDetermined: return .undetermined
        @unknown default: return .undetermined
        }
        #else
        return .restricted
        #endif
    }

    public func requestAccess() async -> CameraPermissionResult {
        #if canImport(AVFoundation)
        switch currentStatus() {
        case .granted:
            return CameraPermissionResult(granted: true, canAskAgain: true)
        case .denied, .restricted:
            return CameraPermissionResult(granted: false, canAskAgain: false)
        case .undetermined:
            let granted = await AVCaptureDevice.requestAccess(for: .video)
            // iOS asks once; after a refusal only Settings can turn it on.
            return CameraPermissionResult(granted: granted, canAskAgain: false)
        }
        #else
        return CameraPermissionResult(granted: false, canAskAgain: false)
        #endif
    }
}

/// Reads the system pasteboard. iOS shows its own Allow Paste prompt; a refusal reads as no text.
@MainActor
public final class SystemPairingClipboard: PairingClipboard {
    public init() {}

    public func readText() async -> PairingClipboardResult {
        #if canImport(UIKit) && !os(macOS)
        guard UIPasteboard.general.hasStrings else { return .text("") }
        guard let text = UIPasteboard.general.string else { return .notPasted }
        return .text(text)
        #else
        return .failed
        #endif
    }
}

/// Whether the phone has any network path (RN networkStatus "offline").
@MainActor
public final class PairingNetworkMonitor {
    public static let shared = PairingNetworkMonitor()
    private let monitor = NWPathMonitor()
    private var offline = false

    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let isOffline = path.status == .unsatisfied
            Task { @MainActor in self?.offline = isOffline }
        }
        monitor.start(queue: DispatchQueue(label: "goat.pairing.network"))
    }

    public func isOffline() -> Bool { offline }
}

#if DEBUG
/// Demo-only Pen service for `-goat-preview-demo` and renders: walks dialling -> code -> checking -> paired with
/// a fixed code. Never used by the shipping defaults (`PairingServices.system()`).
@MainActor
public final class PreviewPenPairingService: PenPairingService {
    public static let demoCode = "482913"
    private var cancelled = false
    private let stepDelay: Duration

    public init(stepDelay: Duration = .milliseconds(900)) {
        self.stepDelay = stepDelay
    }

    public func pair(payload: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? {
        cancelled = false
        onView(.dialling(replacing: false))
        try await Task.sleep(for: stepDelay)
        onView(.requesting)
        try await Task.sleep(for: stepDelay)
        onView(.code(Self.demoCode))
        try await Task.sleep(for: stepDelay * 6)
        if cancelled { return nil }
        onView(.checking)
        try await Task.sleep(for: stepDelay)
        return cancelled ? nil : .paired(machineNodeId: "demo-node")
    }

    public func resume(nodeId: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? {
        .paired(machineNodeId: nodeId)
    }

    public func cancelActivePairing(discardPending: Bool) async { cancelled = true }
    public func discardPending(nodeId: String?) async {}
    public func identified() async throws -> PenIdentityOutcome? { .completed }

    public func pairedMachines() async throws -> [PenPairedMachine] {
        [PenPairedMachine(nodeId: "demo-node", label: "Mac Studio", environmentId: "mac-studio", relayCount: 1)]
    }

    public func pendingNodeIds() async -> [String] { [] }
    public func recoverMachineIdentities() async throws {}
    public func inspectInvite(payload: String) async throws -> String { "Mac Studio" }
}
#endif
