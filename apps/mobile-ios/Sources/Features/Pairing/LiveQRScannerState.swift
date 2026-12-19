import Foundation


/// Camera permission and hardware availability state for `LiveQRScannerView`.
public enum QRCameraPermissionState: String, Sendable, Equatable {
    case notDetermined
    case authorized
    case denied
    case restricted
    case unavailable

    public var requiresSettingsDeepLink: Bool {
        self == .denied || self == .restricted
    }

    public var prefersManualFallback: Bool {
        self == .unavailable || self == .denied || self == .restricted
    }
}

/// Outcome of feeding a decoded QR string into `LiveQRScannerState`.
public enum QRScanDecision: Sendable, Equatable {
    case accepted(ValidatedQRPairingPayload)
    case ignoredAlreadyLatched
    case ignoredDuplicate
    case rejected(String)
}

/// Pure single-fire scan latch and duplicate frame deduplicator for live QR camera scanning.
public struct LiveQRScannerState: Sendable, Equatable {
    public let cooldownInterval: TimeInterval
    public let allowedSchemes: Set<String>
    public let allowedHTTPSHosts: Set<String>
    public let penChannel: GoatPenChannel
    public let allowedPenRelays: Set<String>?

    public private(set) var isLatched: Bool = false
    public private(set) var lastAcceptedFingerprint: String?
    public private(set) var lastAcceptedAt: Date?
    public private(set) var lastAcceptedSummary: String?
    public private(set) var lastRejectionReason: String?
    public private(set) var acceptedCount: Int = 0
    public private(set) var ignoredDuplicateCount: Int = 0

    public init(
        cooldownInterval: TimeInterval = 2.5,
        allowedSchemes: Set<String> = [],
        allowedHTTPSHosts: Set<String> = [],
        penChannel: GoatPenChannel = .release,
        allowedPenRelays: Set<String>? = nil
    ) {
        self.cooldownInterval = max(0, cooldownInterval)
        self.allowedSchemes = allowedSchemes
        self.allowedHTTPSHosts = allowedHTTPSHosts
        self.penChannel = penChannel
        self.allowedPenRelays = allowedPenRelays
    }

    public mutating func processScannedString(_ rawValue: String, now: Date = Date()) -> QRScanDecision {
        if isLatched {
            ignoredDuplicateCount += 1
            return .ignoredAlreadyLatched
        }

        switch QRPairingPayloadValidator.validate(
            rawValue,
            additionalAllowedSchemes: allowedSchemes,
            additionalAllowedHTTPSHosts: allowedHTTPSHosts,
            penChannel: penChannel,
            allowedPenRelays: allowedPenRelays,
            now: now
        ) {
        case .invalid(let reason):
            lastRejectionReason = reason
            return .rejected(reason)

        case .valid(let payload):
            if let previousKey = lastAcceptedFingerprint,
               previousKey == payload.deduplicationKey,
               let previousDate = lastAcceptedAt,
               now.timeIntervalSince(previousDate) < cooldownInterval {
                ignoredDuplicateCount += 1
                return .ignoredDuplicate
            }

            isLatched = true
            lastAcceptedFingerprint = payload.deduplicationKey
            lastAcceptedAt = now
            lastAcceptedSummary = payload.redactedSummary
            lastRejectionReason = nil
            acceptedCount += 1
            return .accepted(payload)
        }
    }

    /// Re-arms the scanner after a completed or dismissed pairing attempt.
    public mutating func armForRescan(clearHistory: Bool = false) {
        isLatched = false
        lastRejectionReason = nil
        if clearHistory {
            lastAcceptedFingerprint = nil
            lastAcceptedAt = nil
            lastAcceptedSummary = nil
        }
    }
}

/// Native iOS `AVCaptureSession` + `AVCaptureMetadataOutput` QR pairing scanner with:
/// - Fail-closed pairing URL validation & zero token logging
/// - Single-fire scan deduplication
/// - Info.plist `NSCameraUsageDescription` TCC crash guard (falls back gracefully when key is absent)
/// - Camera permission denied state with Settings deep-link
/// - Graceful Simulator / macOS fallback to paste/manual entry
/// - Crisp Recessed Precision monochrome corner brackets (`PHIL-01..07`)
