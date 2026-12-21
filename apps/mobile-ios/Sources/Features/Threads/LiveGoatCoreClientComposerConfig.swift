import Foundation

/// Host-authoritative `ThreadCard.engine` configuration parsed from `cards_changed` / `card_changed`
/// so live `loadThreadDetail` reflects the thread's real model, effort, runtime mode, and interaction
/// mode instead of falling back to `ComposerConfiguration()` ("Default, effort High").
struct LiveThreadEngineConfig: Sendable, Equatable {
    let providerInstanceID: String?
    let modelID: String
    let optionSelections: [ProviderOptionSelection]
    let runtimeMode: ComposerRuntimeMode
    let interactionMode: ComposerInteractionMode

    static func parse(from cardObj: [String: Any]) -> LiveThreadEngineConfig? {
        guard let engine = cardObj["engine"] as? [String: Any] else { return nil }
        let selectionObj = engine["modelSelection"] as? [String: Any]
        let modelID = (selectionObj?["model"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty ?? "default"
        let providerInstanceID = (selectionObj?["instanceId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
            ?? (engine["providerInstanceId"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .nilIfEmpty
        let rawOptions = selectionObj?["options"] as? [[String: Any]] ?? []
        let options: [ProviderOptionSelection] = rawOptions.compactMap { entry in
            guard let id = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
                  let rawValue = entry["value"] else {
                return nil
            }
            if let num = rawValue as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() {
                return ProviderOptionSelection(id: id, value: .bool(num.boolValue))
            }
            if let str = (rawValue as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
                return ProviderOptionSelection(id: id, value: .string(str))
            }
            return nil
        }
        let runtimeMode = ((engine["runtimeMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
            .flatMap(ComposerRuntimeMode.init(rawValue:)) ?? .defaultMode
        let rawInteractionMode = (cardObj["interactionMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (engine["interactionMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let interactionMode = rawInteractionMode.flatMap(ComposerInteractionMode.init(rawValue:)) ?? .build
        return LiveThreadEngineConfig(
            providerInstanceID: providerInstanceID,
            modelID: modelID,
            optionSelections: options,
            runtimeMode: runtimeMode,
            interactionMode: interactionMode
        )
    }

    private static func parseOptionSelections(_ rawOptions: [[String: Any]]?) -> [ProviderOptionSelection] {
        (rawOptions ?? []).compactMap { entry in
            guard let id = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
                  let rawValue = entry["value"] else {
                return nil
            }
            if let num = rawValue as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() {
                return ProviderOptionSelection(id: id, value: .bool(num.boolValue))
            }
            if let str = (rawValue as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
                return ProviderOptionSelection(id: id, value: .string(str))
            }
            return nil
        }
    }

    /// Reconstructs `LiveThreadEngineConfig` from `read_page` log lines (`thread.created`,
    /// `thread.changed`, `provider.switched`, `run.accepted.actualExecution`) when a remote
    /// subthread has no cached `ThreadCard` in memory yet.
    static func extractFromLogLines(_ lines: [[String: Any]]) -> LiveThreadEngineConfig? {
        guard !lines.isEmpty else { return nil }
        var providerInstanceID: String?
        var modelID: String?
        var optionSelections: [ProviderOptionSelection] = []
        var runtimeMode: ComposerRuntimeMode = .defaultMode
        var interactionMode: ComposerInteractionMode = .build
        var found = false

        for line in lines {
            guard let type = (line["type"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) else {
                continue
            }
            switch type {
            case "thread.created":
                if let parsed = Self.parse(from: line) {
                    providerInstanceID = parsed.providerInstanceID
                    modelID = parsed.modelID
                    optionSelections = parsed.optionSelections
                    runtimeMode = parsed.runtimeMode
                    interactionMode = parsed.interactionMode
                    found = true
                }
            case "thread.changed":
                if let sel = line["modelSelection"] as? [String: Any] {
                    if let m = (sel["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                        modelID = m
                        found = true
                    }
                    if let inst = (sel["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                        providerInstanceID = inst
                        found = true
                    }
                    if sel["options"] != nil {
                        optionSelections = parseOptionSelections(sel["options"] as? [[String: Any]])
                    }
                }
                if let inst = (line["providerInstanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                    providerInstanceID = inst
                    found = true
                }
                if let rm = ((line["runtimeMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap(ComposerRuntimeMode.init(rawValue:)) {
                    runtimeMode = rm
                    found = true
                }
                if let im = ((line["interactionMode"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap(ComposerInteractionMode.init(rawValue:)) {
                    interactionMode = im
                    found = true
                }
            case "provider.switched":
                if let inst = (line["providerInstanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                    providerInstanceID = inst
                    found = true
                }
                if let sel = line["modelSelection"] as? [String: Any] {
                    if let m = (sel["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                        modelID = m
                        found = true
                    }
                    if let inst = (sel["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                        providerInstanceID = inst
                    }
                    optionSelections = parseOptionSelections(sel["options"] as? [[String: Any]])
                }
            case "run.accepted":
                if !found, let exec = line["actualExecution"] as? [String: Any] {
                    let sel = exec["modelSelection"] as? [String: Any]
                    let m = (sel?["model"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    let inst = (exec["providerInstanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                        ?? (sel?["instanceId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    if m != nil || inst != nil {
                        modelID = m ?? "default"
                        providerInstanceID = inst
                        optionSelections = parseOptionSelections(sel?["options"] as? [[String: Any]])
                        found = true
                    }
                }
            default:
                break
            }
        }
        guard found else { return nil }
        return LiveThreadEngineConfig(
            providerInstanceID: providerInstanceID,
            modelID: modelID ?? "default",
            optionSelections: optionSelections,
            runtimeMode: runtimeMode,
            interactionMode: interactionMode
        )
    }

    func toComposerConfiguration(availableModels: [ComposerModelOption]) -> ComposerConfiguration {
        let matched = ComposerModelOption.resolve(
            in: availableModels,
            modelID: modelID,
            providerInstanceID: providerInstanceID
        )
        let label: String
        if let matched {
            label = matched.displayName
        } else if modelID == "default" {
            label = "Default"
        } else {
            label = modelID
        }
        let effort = Self.resolveEffort(from: optionSelections) ?? .high
        return ComposerConfiguration(
            modelID: modelID,
            modelLabel: label,
            providerInstanceID: providerInstanceID ?? matched?.providerInstanceID,
            effort: effort,
            runtimeMode: runtimeMode,
            interactionMode: interactionMode,
            optionSelections: optionSelections
        )
    }

    static func enrichLabel(
        for configuration: ComposerConfiguration,
        availableModels: [ComposerModelOption]
    ) -> ComposerConfiguration {
        guard configuration.modelID != "default",
              let matched = ComposerModelOption.resolve(
                  in: availableModels,
                  modelID: configuration.modelID,
                  providerInstanceID: configuration.providerInstanceID
              ) else {
            return configuration
        }
        let trimmedLabel = configuration.modelLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedLabel.isEmpty || trimmedLabel == "Default" || trimmedLabel == configuration.modelID {
            var updated = configuration
            updated.modelLabel = matched.displayName
            if updated.providerInstanceID == nil {
                updated.providerInstanceID = matched.providerInstanceID
            }
            return updated
        }
        return configuration
    }

    static func resolveEffort(from options: [ProviderOptionSelection]) -> ReasoningEffortLevel? {
        let reasoningIDs: Set<String> = ["reasoningeffort", "reasoning_effort", "effort", "reasoning", "thinking"]
        for opt in options {
            let lowerID = opt.id.lowercased()
            guard reasoningIDs.contains(lowerID) else {
                continue
            }
            guard case let .string(raw) = opt.value else { continue }
            switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "low", "minimal": return .low
            case "medium", "med": return .medium
            case "high": return .high
            case "max", "xhigh": return .max
            default: continue
            }
        }
        return nil
    }

    static func parseOptionDescriptors(from capabilities: [String: Any]?) -> [ProviderOptionDescriptor] {
        guard let rawList = capabilities?["optionDescriptors"] as? [[String: Any]] else { return [] }
        return rawList.compactMap { entry -> ProviderOptionDescriptor? in
            guard let id = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
                  let label = (entry["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
                  let type = (entry["type"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() else {
                return nil
            }
            let description = (entry["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            let role = ((entry["role"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap(ProviderOptionRole.init(rawValue:))
            switch type {
            case "select":
                let rawChoices = entry["options"] as? [[String: Any]] ?? []
                let choices: [ProviderOptionChoice] = rawChoices.compactMap { c in
                    guard let cid = (c["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
                          let clabel = (c["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty else {
                        return nil
                    }
                    let cdesc = (c["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    let isDefault = (c["isDefault"] as? Bool) ?? false
                    return ProviderOptionChoice(id: cid, label: clabel, description: cdesc, isDefault: isDefault)
                }
                let currentValue = (entry["currentValue"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                let promptInjected = (entry["promptInjectedValues"] as? [String]) ?? []
                return .select(
                    id: id,
                    label: label,
                    description: description,
                    options: choices,
                    currentValue: currentValue,
                    promptInjectedValues: promptInjected,
                    role: role
                )
            case "boolean":
                let currentValue = entry["currentValue"] as? Bool
                return .boolean(id: id, label: label, description: description, currentValue: currentValue)
            default:
                return nil
            }
        }
    }

    /// Returns true while `current` represents either the unchanged pre-write baseline or a split-event
    /// intermediate `card_changed` (e.g., `interactionMode`/`runtimeMode` flushed before `SwitchProvider`
    /// commits `modelSelection`), so local pending model selection is not wiped prematurely.
    func matchesPendingWrite(
        current: LiveThreadEngineConfig,
        pending: ComposerConfiguration
    ) -> Bool {
        if self == current { return true }
        let sameModelAndProvider = current.modelID == modelID
            && current.providerInstanceID == providerInstanceID
        guard sameModelAndProvider else { return false }
        let pendingChangesModelOrProvider = pending.modelID != modelID
            || (pending.providerInstanceID != nil && pending.providerInstanceID != providerInstanceID)
        guard pendingChangesModelOrProvider else { return false }
        let runtimeConsistent = current.runtimeMode == runtimeMode || current.runtimeMode == pending.runtimeMode
        let interactionConsistent = current.interactionMode == interactionMode || current.interactionMode == pending.interactionMode
        let optionsUnchanged = current.optionSelections == optionSelections
        return runtimeConsistent && interactionConsistent && optionsUnchanged
    }

    /// Returns true when the host's authoritative `ThreadCard.engine` already reflects `config`.
    func matchesConfiguration(_ config: ComposerConfiguration) -> Bool {
        let modelMatches = modelID == config.modelID
        let providerMatches = config.providerInstanceID == nil
            || config.providerInstanceID == "default"
            || providerInstanceID == config.providerInstanceID
        return modelMatches
            && providerMatches
            && runtimeMode == config.runtimeMode
            && interactionMode == config.interactionMode
    }

    struct ResolvedModelSelection {
        let instanceID: String
        let matchedModel: ComposerModelOption?
        let sanitizedConfig: ComposerConfiguration
        let wireOptions: [[String: Any]]
    }

    /// Resolves exact `providerInstanceId` and strictly sanitized `optionSelections` for `change_thread`:
    /// 1. Explicit picker `providerInstanceID` is always preserved (never downgraded to `"default"`).
    /// 2. Same-provider model switch preserves `priorEngine.providerInstanceID` when that provider offers
    ///    the model or when the catalog misses; cross-provider picks with `nil` instance resolve to the
    ///    target model's provider from the catalog (never stale `priorEngine`).
    /// 3. `optionSelections` are filtered strictly against `matchedModel.optionDescriptors` (and stale
    ///    options from another provider are dropped on catalog miss) so host `explicit_pick` never rejects.
    static func resolveModelSelection(
        for configuration: ComposerConfiguration,
        priorEngine: LiveThreadEngineConfig?,
        availableModels: [ComposerModelOption],
        catalogFallbackInstanceID: String?
    ) -> ResolvedModelSelection {
        let explicitInstance = configuration.providerInstanceID?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
        let priorInstance = priorEngine?.providerInstanceID?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
        let catalogFallback = catalogFallbackInstanceID?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty

        let resolvedInstanceID: String
        if let explicitInstance {
            resolvedInstanceID = explicitInstance
        } else if let priorInstance,
                  availableModels.contains(where: { $0.id == configuration.modelID && $0.providerInstanceID == priorInstance }) {
            resolvedInstanceID = priorInstance
        } else if let catalogModelInstance = availableModels.first(where: {
            $0.id == configuration.modelID && ($0.providerInstanceID?.isEmpty == false)
        })?.providerInstanceID {
            resolvedInstanceID = catalogModelInstance
        } else if let priorInstance {
            resolvedInstanceID = priorInstance
        } else if let catalogFallback {
            resolvedInstanceID = catalogFallback
        } else {
            resolvedInstanceID = "default"
        }

        let matchedModel = ComposerModelOption.resolve(
            in: availableModels,
            modelID: configuration.modelID,
            providerInstanceID: resolvedInstanceID
        )
        let isSwitchingProviderOrModel = (priorInstance != nil && priorInstance != resolvedInstanceID)
            || (priorEngine != nil && priorEngine?.modelID != configuration.modelID)

        let cleanSelections = sanitizedOptionSelections(
            for: configuration,
            matchedModel: matchedModel,
            droppingUnverifiedOnSwitch: isSwitchingProviderOrModel
        )
        var sanitizedConfig = enrichLabel(for: configuration, availableModels: availableModels)
        if resolvedInstanceID != "default" {
            sanitizedConfig.providerInstanceID = resolvedInstanceID
        }
        sanitizedConfig.optionSelections = cleanSelections

        let wireOpts = wireOptions(
            for: sanitizedConfig,
            matchedModel: matchedModel,
            droppingUnverifiedOnSwitch: isSwitchingProviderOrModel
        )
        return ResolvedModelSelection(
            instanceID: resolvedInstanceID,
            matchedModel: matchedModel,
            sanitizedConfig: sanitizedConfig,
            wireOptions: wireOpts
        )
    }

    static func sanitizedOptionSelections(
        for configuration: ComposerConfiguration,
        matchedModel: ComposerModelOption?,
        droppingUnverifiedOnSwitch: Bool = false
    ) -> [ProviderOptionSelection] {
        let legacyReasoningIDs: Set<String> = ["reasoningeffort", "reasoning_effort", "effort", "reasoning", "thinking"]
        if let matchedModel {
            if !matchedModel.optionDescriptors.isEmpty {
                return ComposerProviderOptions.selections(
                    validOn: matchedModel,
                    from: configuration.optionSelections
                )
            }
            if !matchedModel.supportsReasoningEffort {
                return []
            }
            return configuration.optionSelections.filter { opt in
                guard legacyReasoningIDs.contains(opt.id.lowercased()) else { return false }
                if case .string(let val) = opt.value {
                    return !val.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                }
                return false
            }
        }
        return droppingUnverifiedOnSwitch ? [] : configuration.optionSelections
    }

    static func wireOptions(
        for configuration: ComposerConfiguration,
        matchedModel: ComposerModelOption?,
        droppingUnverifiedOnSwitch: Bool = false
    ) -> [[String: Any]] {
        var options = sanitizedOptionSelections(
            for: configuration,
            matchedModel: matchedModel,
            droppingUnverifiedOnSwitch: droppingUnverifiedOnSwitch
        )
        if let reasoningDescriptor = matchedModel?.optionDescriptors.first(where: ComposerProviderOptions.isReasoning) {
            if !options.contains(where: { $0.id == reasoningDescriptor.id }) {
                let targetEffort = configuration.effort.rawValue.lowercased()
                let choices = ComposerProviderOptions.selectableChoices(reasoningDescriptor)
                if let matchedChoice = choices.first(where: { $0.id.lowercased() == targetEffort }) {
                    options.append(ProviderOptionSelection(id: reasoningDescriptor.id, value: .string(matchedChoice.id)))
                }
            }
        } else if matchedModel?.supportsReasoningEffort == true {
            let legacyReasoningIDs: Set<String> = ["reasoningeffort", "reasoning_effort", "effort", "reasoning", "thinking"]
            let hasReasoningSelection = options.contains(where: { legacyReasoningIDs.contains($0.id.lowercased()) })
            if !hasReasoningSelection {
                options.append(ProviderOptionSelection(id: "reasoningEffort", value: .string(configuration.effort.rawValue.lowercased())))
            }
        }
        return options.map { opt -> [String: Any] in
            let val: Any = switch opt.value {
            case .string(let s): s
            case .bool(let b): b
            }
            return ["id": opt.id, "value": val]
        }
    }
}

/// 1:1 Swift port of RN `packages/client-runtime/src/operations/threadTitle.ts:13-56`
/// (`deriveThreadTitleSeed`) and `packages/goat2-client/src/shared/String.ts:1-9` (`truncate`).
enum LiveThreadTitleSeed {
    struct AttachmentInput: Sendable {
        let type: String
        let name: String
    }

    static let defaultMaxLength = 50

    static func derive(
        text: String,
        attachments: [AttachmentInput],
        fallbackLabels: [String?] = []
    ) -> String {
        let promptText = threadTitleTextFromPrompt(text)
        if !promptText.isEmpty {
            return truncate(promptText)
        }

        let imageCount = attachments.filter { $0.type == "image" }.count
        if imageCount > 0 {
            return imageCount == 1 ? "Attached image" : "Attached images"
        }

        if let firstName = attachments.first?.name {
            let normalizedName = normalizeTitleSeed(firstName)
            if !normalizedName.isEmpty {
                return truncate("File: \(normalizedName)")
            }
        }

        for label in fallbackLabels {
            guard let label else { continue }
            let normalized = normalizeTitleSeed(label)
            if !normalized.isEmpty {
                return truncate(normalized)
            }
        }

        return "New thread"
    }

    static func threadTitleTextFromPrompt(_ value: String) -> String {
        var imageIDs: Set<String> = []
        let replacedContext = replaceContextReferences(value, imageIDs: &imageIDs)
        let plain = normalizeTitleSeed(composerFileLinksToPlainText(replacedContext))
        if !plain.isEmpty {
            return plain
        }
        if !imageIDs.isEmpty {
            return imageIDs.count == 1 ? "Attached image" : "Attached images"
        }
        return ""
    }

    static func truncate(_ text: String, maxLength: Int = defaultMaxLength) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let scalars = Array(trimmed.unicodeScalars)
        guard scalars.count > maxLength else { return trimmed }
        let prefix = String(String.UnicodeScalarView(scalars.prefix(maxLength)))
        let trimmedEnd = prefix.replacingOccurrences(of: #"\s+$"#, with: "", options: .regularExpression)
        return "\(trimmedEnd)..."
    }

    private static func normalizeTitleSeed(_ value: String) -> String {
        let withoutCitations = assistantCitationsToPlainText(value)
        let collapsed = withoutCitations
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
        return collapsed.precomposedStringWithCanonicalMapping
    }

    private static func replaceContextReferences(_ text: String, imageIDs: inout Set<String>) -> String {
        guard let regex = contextLinkRegex else { return text }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return text }
        var out = ""
        var cursor = 0
        for m in matches {
            out += ns.substring(with: NSRange(location: cursor, length: m.range.location - cursor))
            let label = ns.substring(with: m.range(at: 2))
            let kind = ns.substring(with: m.range(at: 3)).lowercased()
            let ctxID = ns.substring(with: m.range(at: 4))
            if kind == "image" {
                imageIDs.insert(ctxID)
            } else {
                out += label
            }
            cursor = m.range.location + m.range.length
        }
        out += ns.substring(from: cursor)
        return out
    }

    private static func assistantCitationsToPlainText(_ text: String) -> String {
        guard let regex = citationLinkRegex else { return text }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return text }
        var out = ""
        var cursor = 0
        for m in matches {
            out += ns.substring(with: NSRange(location: cursor, length: m.range.location - cursor))
            let href = ns.substring(with: m.range(at: 1))
            if let comps = URLComponents(string: href),
               let items = comps.queryItems {
                let decodeForm: (String?) -> String? = { raw in
                    let decoded = raw?.replacingOccurrences(of: "+", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
                    return decoded?.isEmpty == false ? decoded : nil
                }
                if let quoted = decodeForm(items.first(where: { $0.name == "text" })?.value) {
                    if let comment = decodeForm(items.first(where: { $0.name == "comment" })?.value) {
                        out += "\(quoted)\nComment: \(comment)"
                    } else {
                        out += quoted
                    }
                } else {
                    out += ns.substring(with: m.range)
                }
            } else {
                out += ns.substring(with: m.range)
            }
            cursor = m.range.location + m.range.length
        }
        out += ns.substring(from: cursor)
        return out
    }

    private static func composerFileLinksToPlainText(_ text: String) -> String {
        guard let regex = fileLinkRegex else { return text }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return text }
        var out = ""
        var cursor = 0
        for m in matches {
            out += ns.substring(with: NSRange(location: cursor, length: m.range.location - cursor))
            let prefix = ns.substring(with: m.range(at: 1))
            let rawLabel = ns.substring(with: m.range(at: 2))
            let encodedPath = ns.substring(with: m.range(at: 3))
            let decoded = encodedPath.removingPercentEncoding ?? encodedPath
            let unescapedLabel = rawLabel
                .replacingOccurrences(of: "&#91;", with: "[")
                .replacingOccurrences(of: "&#93;", with: "]")
                .replacingOccurrences(of: #"\\(.)"#, with: "$1", options: .regularExpression)
            let lastSep = [decoded.lastIndex(of: "/"), decoded.lastIndex(of: "\\")].compactMap { $0 }.max()
            let basename = lastSep.map { String(decoded[decoded.index(after: $0)...]) } ?? decoded
            let isExternal = decoded.contains("://") || encodedPath.hasPrefix("//")
            if !isExternal && !basename.isEmpty && unescapedLabel == basename {
                out += prefix + unescapedLabel
            } else {
                out += ns.substring(with: m.range)
            }
            cursor = m.range.location + m.range.length
        }
        out += ns.substring(from: cursor)
        return out
    }

    private static let contextLinkRegex = try? NSRegularExpression(
        pattern: #"(!?)\[([^\]\n]{0,512})\]\((?:goat-context|t3-context)://v1/([a-z][a-z0-9-]{0,39})/([a-zA-Z0-9_-]{1,128})\)"#
    )
    private static let citationLinkRegex = try? NSRegularExpression(
        pattern: #"\[Assistant quote\]\(((?:goat-citation|t3-citation)://v1/[^\s)]+)\)"#
    )
    private static let fileLinkRegex = try? NSRegularExpression(
        pattern: #"(^|\s)\[([^\[\]\n]{1,512})\]\(([^)\s]+)\)(?=\s|$)"#
    )
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
