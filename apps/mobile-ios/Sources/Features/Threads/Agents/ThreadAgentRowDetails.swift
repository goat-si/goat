import Foundation

/// Projected inputs of RN SubagentRow.tsx:171-194, 217-245. The core binding supplies these when known.
public struct ThreadAgentRowDetails: Sendable, Equatable {
    public var providerDriver: String?
    public var branch: String?
    public var folder: String?
    public var memoryGrantCeiling: String?
    public var currentMemoryAccess: String?
    public var currentMemoryReason: String?

    public init(providerDriver: String? = nil, branch: String? = nil, folder: String? = nil,
                memoryGrantCeiling: String? = nil, currentMemoryAccess: String? = nil, currentMemoryReason: String? = nil) {
        self.providerDriver = providerDriver
        self.branch = branch
        self.folder = folder
        self.memoryGrantCeiling = memoryGrantCeiling
        self.currentMemoryAccess = currentMemoryAccess
        self.currentMemoryReason = currentMemoryReason
    }

    var memoryLabel: String? {
        guard memoryGrantCeiling != nil || currentMemoryAccess != nil else { return nil }
        guard var label = Self.limitLabel(memoryGrantCeiling ?? "none") else { return nil }
        if let level = currentMemoryAccess.flatMap(Self.accessLabel) {
            label += " · \(level)"
            if let reason = currentMemoryReason.flatMap(Self.reasonLabel) { label += " (\(reason))" }
        }
        return label
    }

    private static func limitLabel(_ ceiling: String) -> String? {
        switch ceiling {
        case "none": GoatL10n.sourceText("Memory limit: none")
        case "read": GoatL10n.sourceText("Memory limit: read")
        case "read_write": GoatL10n.sourceText("Memory limit: read & write")
        default: nil
        }
    }

    private static func accessLabel(_ access: String) -> String? {
        switch access {
        case "none": GoatL10n.sourceText("Allowed now: None")
        case "read": GoatL10n.sourceText("Allowed now: Read only")
        case "read_write": GoatL10n.sourceText("Allowed now: Read and write")
        default: nil
        }
    }

    private static func reasonLabel(_ reason: String) -> String? {
        switch reason {
        case "policy_unready": GoatL10n.sourceText("Policy is not ready")
        case "environment_off": GoatL10n.sourceText("Agent memory access is off")
        case "legacy_none": GoatL10n.sourceText("No saved access")
        case "ceiling": GoatL10n.sourceText("Within the saved limit")
        case "read_only_destination": GoatL10n.sourceText("Destination allows reading only")
        case "dispatch_scope": GoatL10n.sourceText("Limited by dispatch permissions")
        default: nil
        }
    }
}
