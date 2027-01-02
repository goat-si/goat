import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// One selectable reasoning effort stop projected from a model's reasoning option descriptor.
public struct ComposerModelEffortOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let isDefault: Bool

    public init(id: String, label: String, isDefault: Bool = false) {
        self.id = id
        self.label = label
        self.isDefault = isDefault
    }
}

/// Normalized capability summary projected from a catalog model via Rust `goat2-client-core` FFI
/// (with a 1:1 deterministic fallback when the xcframework is not linked in SwiftPM test targets).
public struct ComposerModelCapabilities: Sendable, Equatable, Hashable {
    public static let empty = ComposerModelCapabilities()

    public let contextLabel: String?
    public let maxOutputLabel: String?
    /// Ordered subset of `"image"`, `"video"`, `"audio"`, `"pdf"`.
    public let modalities: [String]
    public let hasImage: Bool
    public let hasVideo: Bool
    public let hasAudio: Bool
    public let hasPdf: Bool
    public let hasReasoning: Bool
    public let hasFast: Bool
    public let hasWebSearch: Bool
    public let hasMultiAgent: Bool
    public let isRetiring: Bool
    public let upgradeTargetSlug: String?
    public let effortOptions: [ComposerModelEffortOption]
    public let defaultEffortID: String?
    public let hasExplicitOptionDescriptors: Bool

    public init(
        contextLabel: String? = nil,
        maxOutputLabel: String? = nil,
        modalities: [String] = [],
        hasImage: Bool = false,
        hasVideo: Bool = false,
        hasAudio: Bool = false,
        hasPdf: Bool = false,
        hasReasoning: Bool = false,
        hasFast: Bool = false,
        hasWebSearch: Bool = false,
        hasMultiAgent: Bool = false,
        isRetiring: Bool = false,
        upgradeTargetSlug: String? = nil,
        effortOptions: [ComposerModelEffortOption] = [],
        defaultEffortID: String? = nil,
        hasExplicitOptionDescriptors: Bool = false
    ) {
        self.contextLabel = contextLabel
        self.maxOutputLabel = maxOutputLabel
        self.modalities = modalities
        self.hasImage = hasImage
        self.hasVideo = hasVideo
        self.hasAudio = hasAudio
        self.hasPdf = hasPdf
        self.hasReasoning = hasReasoning
        self.hasFast = hasFast
        self.hasWebSearch = hasWebSearch
        self.hasMultiAgent = hasMultiAgent
        self.isRetiring = isRetiring
        self.upgradeTargetSlug = upgradeTargetSlug
        self.effortOptions = effortOptions
        self.defaultEffortID = defaultEffortID
        self.hasExplicitOptionDescriptors = hasExplicitOptionDescriptors
    }

    public var hasVisibleMetadata: Bool {
        contextLabel != nil || maxOutputLabel != nil || !modalities.isEmpty
            || hasFast || hasWebSearch || hasMultiAgent || hasReasoning
            || isRetiring || upgradeTargetSlug != nil
    }
}

/// Thin Swift facade over `goat2_client_core::thread_control::summarize_model_capabilities_json`.
public enum ComposerModelCapabilitiesResolver {
    private static let reasoningIDsLower: Set<String> = [
        "reasoningeffort", "effort", "reasoning", "variant", "reasoning_effort",
        "thinking", "thinking_level", "thinkinglevel", "thought_level", "thoughtlevel",
    ]
    private static let fastServiceTierIDs: Set<String> = ["fast", "ultrafast", "priority"]
    private static let fastSpeedTierIDs: Set<String> = ["fast", "ultrafast"]

    public static func formatContextWindowTokens(_ tokens: Int?) -> String? {
        guard let tokens, tokens > 0 else { return nil }
        #if canImport(GoatClientCore)
        return GoatClientCore.formatContextWindowTokens(tokens: UInt64(tokens))
        #else
        if tokens >= 1_000_000 {
            if tokens >= 1_048_576 && tokens % 1_048_576 == 0 { return "\(tokens / 1_048_576)M" }
            if tokens % 1_000_000 == 0 { return "\(tokens / 1_000_000)M" }
            let formatted = String(format: "%.1f", Double(tokens) / 1_000_000.0)
            let trimmed = formatted.hasSuffix(".0") ? String(formatted.dropLast(2)) : formatted
            return "\(trimmed)M"
        }
        if tokens >= 1_000 {
            let k = (tokens % 1_000 != 0 && tokens % 1_024 == 0)
                ? tokens / 1_024
                : Int((Double(tokens) / 1_000.0).rounded())
            return "\(k)K"
        }
        return "\(tokens)"
        #endif
    }

    public static func summarize(rawModel: [String: Any]) -> ComposerModelCapabilities {
        #if canImport(GoatClientCore)
        if JSONSerialization.isValidJSONObject(rawModel),
           let data = try? JSONSerialization.data(withJSONObject: rawModel),
           let json = String(data: data, encoding: .utf8),
           let ffi = try? GoatClientCore.summarizeModelCapabilities(modelJson: json) {
            return ComposerModelCapabilities(
                contextLabel: ffi.contextLabel,
                maxOutputLabel: ffi.maxOutputLabel,
                modalities: ffi.modalities,
                hasImage: ffi.hasImage,
                hasVideo: ffi.hasVideo,
                hasAudio: ffi.hasAudio,
                hasPdf: ffi.hasPdf,
                hasReasoning: ffi.hasReasoning,
                hasFast: ffi.hasFast,
                hasWebSearch: ffi.hasWebSearch,
                hasMultiAgent: ffi.hasMultiAgent,
                isRetiring: ffi.isRetiring,
                upgradeTargetSlug: ffi.upgradeTargetSlug,
                effortOptions: ffi.effortOptions.map {
                    ComposerModelEffortOption(id: $0.id, label: $0.label, isDefault: $0.isDefault)
                },
                defaultEffortID: ffi.defaultEffortId,
                hasExplicitOptionDescriptors: ffi.hasExplicitOptionDescriptors
            )
        }
        #endif
        let caps = (rawModel["capabilities"] as? [String: Any]) ?? rawModel
        let rawDescriptors = (caps["optionDescriptors"] as? [[String: Any]])
            ?? (rawModel["optionDescriptors"] as? [[String: Any]])
            ?? (rawModel["options"] as? [[String: Any]])
        let hasExplicitDescriptors = rawDescriptors != nil
        let descriptors = LiveThreadEngineConfig.parseOptionDescriptors(fromModel: rawModel)
        let (effortOptions, defaultEffortID) = extractEfforts(from: descriptors)

        let inputModalities = caps["inputModalities"] as? [String: Any]
        let hasImage = exactBool(inputModalities?["image"]) == true
        let hasVideo = exactBool(inputModalities?["video"]) == true || (caps["videoInput"] != nil && !(caps["videoInput"] is NSNull))
        let hasAudio = exactBool(inputModalities?["audio"]) == true || (caps["audioInput"] != nil && !(caps["audioInput"] is NSNull))
        let hasPdf = exactBool(inputModalities?["pdf"]) == true
        var modalities: [String] = []
        if hasImage { modalities.append("image") }
        if hasVideo { modalities.append("video") }
        if hasAudio { modalities.append("audio") }
        if hasPdf { modalities.append("pdf") }

        let supportsReasoningFlag = exactBool(caps["supportsReasoning"]) ?? exactBool(rawModel["supportsReasoningEffort"])
        let hasReasoning = supportsReasoningFlag == true
            || !effortOptions.isEmpty
            || descriptors.contains(where: isReasoningSelectOrThinkingBool)
        let hasFast = exactBool(caps["supportsFastMode"]) == true
            || hasFastTierArray(rawModel["additionalSpeedTiers"])
            || hasFastTierArray(caps["additionalSpeedTiers"])
            || descriptors.contains(where: descriptorOffersFast)

        let isRetiring: Bool = {
            if let s = nonEmpty(caps["retirementAt"]) { return !s.isEmpty }
            if let n = positiveInt(caps["retirementAt"]) { return n > 0 }
            return false
        }()

        return ComposerModelCapabilities(
            contextLabel: formatContextWindowTokens(positiveInt(caps["contextWindowTokens"])),
            maxOutputLabel: formatContextWindowTokens(positiveInt(caps["maxOutputTokens"])),
            modalities: modalities,
            hasImage: hasImage,
            hasVideo: hasVideo,
            hasAudio: hasAudio,
            hasPdf: hasPdf,
            hasReasoning: hasReasoning,
            hasFast: hasFast,
            hasWebSearch: exactBool(caps["supportsWebSearch"]) == true,
            hasMultiAgent: exactBool(caps["supportsMultiAgent"]) == true,
            isRetiring: isRetiring,
            upgradeTargetSlug: nonEmpty(caps["upgradeTargetSlug"]),
            effortOptions: effortOptions,
            defaultEffortID: defaultEffortID,
            hasExplicitOptionDescriptors: hasExplicitDescriptors
        )
    }

    /// Maps descriptor-derived effort options into exact `ReasoningEffortLevel` steps and default.
    /// Never falls back to blanket `ReasoningEffortLevel.allCases`.
    public static func effortLevels(
        from capabilities: ComposerModelCapabilities,
        supportsReasoningFallback: Bool
    ) -> (levels: [ReasoningEffortLevel], defaultEffort: ReasoningEffortLevel?) {
        if !capabilities.effortOptions.isEmpty {
            var levels: [ReasoningEffortLevel] = []
            for opt in capabilities.effortOptions {
                if let level = mapEffortLevel(id: opt.id, label: opt.label), !levels.contains(level) {
                    levels.append(level)
                }
            }
            let mappedDefault = capabilities.defaultEffortID.flatMap { id in
                let label = capabilities.effortOptions.first(where: { $0.id == id })?.label ?? id
                return mapEffortLevel(id: id, label: label)
            }.flatMap { levels.contains($0) ? $0 : nil }
            return (levels, mappedDefault ?? levels.last)
        }
        if capabilities.hasExplicitOptionDescriptors || !supportsReasoningFallback {
            return ([], nil)
        }
        return ([.low, .medium, .high], .high)
    }

    public static func effortOptions(from descriptors: [ProviderOptionDescriptor]) -> (options: [ComposerModelEffortOption], defaultID: String?) {
        extractEfforts(from: descriptors)
    }

    private static func extractEfforts(from descriptors: [ProviderOptionDescriptor]) -> ([ComposerModelEffortOption], String?) {
        guard let reasoning = descriptors.first(where: { d in
            guard case .select = d.kind else { return false }
            return d.role == .reasoning || reasoningIDsLower.contains(d.id.lowercased())
        }), case .select(let choices, let currentValue, let injected) = reasoning.kind else {
            return ([], nil)
        }
        let filtered = choices.filter { choice in
            !injected.contains(choice.id)
                && !(reasoning.id.lowercased() == "reasoningeffort" && choice.id.lowercased() == "persistent")
        }
        let options = filtered.map { ComposerModelEffortOption(id: $0.id, label: $0.label, isDefault: $0.isDefault) }
        guard !options.isEmpty else { return ([], nil) }
        let defaultID = currentValue.flatMap { curr in
            options.first(where: { $0.id.caseInsensitiveCompare(curr) == .orderedSame })?.id
        } ?? options.first(where: \.isDefault)?.id
        return (options, defaultID)
    }

    private static func mapEffortLevel(id: String, label: String) -> ReasoningEffortLevel? {
        for raw in [id, label] {
            switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "low", "minimal", "min": return .low
            case "medium", "med", "standard", "normal", "default": return .medium
            case "high": return .high
            case "max", "xhigh", "extra high", "extra_high", "extra-high", "ultrabrowse", "ultra", "highest": return .max
            default: continue
            }
        }
        return nil
    }

    private static func isReasoningSelectOrThinkingBool(_ d: ProviderOptionDescriptor) -> Bool {
        switch d.kind {
        case .select: return d.role == .reasoning || reasoningIDsLower.contains(d.id.lowercased())
        case .boolean: return d.id.lowercased() == "thinking"
        }
    }

    private static func descriptorOffersFast(_ d: ProviderOptionDescriptor) -> Bool {
        let lower = d.id.lowercased()
        switch d.kind {
        case .boolean: return lower == "fastmode"
        case .select(let options, _, _):
            if lower == "servicetier" || lower == "speed" {
                return options.contains { fastServiceTierIDs.contains($0.id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
            }
            if lower == "additionalspeedtiers" {
                return options.contains { fastSpeedTierIDs.contains($0.id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
            }
            return false
        }
    }

    private static func hasFastTierArray(_ raw: Any?) -> Bool {
        (raw as? [String])?.contains {
            fastSpeedTierIDs.contains($0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
        } == true
    }

    private static func exactBool(_ raw: Any?) -> Bool? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() else { return nil }
        return num.boolValue
    }

    private static func positiveInt(_ raw: Any?) -> Int? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
        let d = num.doubleValue
        guard d.isFinite, d > 0, d <= Double(Int.max - 1024) else { return nil }
        let rounded = Int(d.rounded())
        return rounded > 0 ? rounded : nil
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
