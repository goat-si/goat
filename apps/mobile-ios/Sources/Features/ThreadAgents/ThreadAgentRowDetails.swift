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
        let saved = ["none": "none", "read": "read", "read_write": "read & write"][memoryGrantCeiling ?? "none"]
        guard let saved else { return nil }
        var label = "Memory limit: \(saved)"
        if let currentMemoryAccess, let level = ["none": "None", "read": "Read only", "read_write": "Read and write"][currentMemoryAccess] {
            label += " · Allowed now: \(level)"
            let reasons = ["policy_unready": "Policy is not ready", "environment_off": "Agent memory access is off",
                           "legacy_none": "No saved access", "ceiling": "Within the saved limit",
                           "read_only_destination": "Destination allows reading only", "dispatch_scope": "Limited by dispatch permissions"]
            if let currentMemoryReason, let reason = reasons[currentMemoryReason] { label += " (\(reason))" }
        }
        return label
    }
}
