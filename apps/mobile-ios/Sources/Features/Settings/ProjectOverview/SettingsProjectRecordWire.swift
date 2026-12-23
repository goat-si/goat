import Foundation

extension SettingsProjectRecord {
    /// The projects of a `projects` frame.
    static func list(from root: [String: Any]) -> [SettingsProjectRecord]? {
        (root["projects"] as? [[String: Any]])?.compactMap(parse)
    }

    static func parse(_ object: [String: Any]) -> SettingsProjectRecord? {
        guard let id = (object["id"] as? String)?.trimmedNonEmpty else { return nil }
        let mode: ProjectThreadEnvMode = switch object["defaultThreadEnvMode"] as? String {
        case "local": .local
        case "worktree": .worktree
        default: .inherit
        }
        return SettingsProjectRecord(
            projectID: id, title: object["title"] as? String ?? "", workspaceRoot: object["workspaceRoot"] as? String ?? "",
            defaultModel: (object["defaultModelSelection"] as? [String: Any]).flatMap(SettingsProjectModelSelection.init(wire:)),
            threadEnvMode: mode, autoPull: object["autoPull"] as? Bool ?? false,
            repositoryActionsEnabled: object["repositoryActionsEnabled"] as? Bool,
            icon: (object["projectIcon"] as? [String: Any]).map(SettingsProjectIcon.init(wire:)),
            scripts: (object["scripts"] as? [[String: Any]] ?? []).compactMap(SettingsProjectScriptRecord.init(wire:)),
            memberRoots: (object["memberRoots"] as? [[String: Any]] ?? []).compactMap(SettingsProjectMemberRoot.init(wire:))
        )
    }
}

extension SettingsProjectModelSelection {
    init?(wire: [String: Any]) {
        guard let instance = (wire["instanceId"] as? String)?.trimmedNonEmpty, let model = (wire["model"] as? String)?.trimmedNonEmpty else { return nil }
        self.init(
            instanceID: instance, model: model,
            optionsJSON: (wire["options"] as? [Any]).map { LiveGoatCoreClientProjections.encodeJSON(["options": $0]) }
        )
    }

    var wire: [String: Any] {
        var out: [String: Any] = ["instanceId": instanceID, "model": model]
        if let options = optionsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["options"] { out["options"] = options }
        return out
    }
}

extension SettingsProjectIcon {
    init(wire: [String: Any]) {
        let color = wire["color"] as? String ?? "gray"
        // An older computer writes a monogram as a symbol that carries its letters (project.rs ProjectIcon).
        if let text = (wire["text"] ?? wire["monogramText"] ?? wire["monogram"]) as? String {
            self = .monogram(text: text, color: color)
        } else if wire["kind"] as? String == "emoji", let emoji = wire["emoji"] as? String {
            self = .emoji(emoji)
        } else if wire["kind"] as? String == "lucide", let name = wire["name"] as? String {
            self = .symbol(name: name, color: color)
        } else {
            self = .other
        }
    }

    /// Nil for an icon this app cannot write back.
    var wire: [String: Any]? {
        switch self {
        case .monogram(let text, let color): ["kind": "monogram", "text": text, "color": color]
        case .emoji(let emoji): ["kind": "emoji", "emoji": emoji]
        case .symbol(let name, let color): ["kind": "lucide", "name": name, "color": color]
        case .other: nil
        }
    }
}

extension SettingsProjectScriptRecord {
    init?(wire: [String: Any]) {
        guard let id = (wire["id"] as? String)?.trimmedNonEmpty, let command = wire["command"] as? String else { return nil }
        self.init(id: id, name: (wire["name"] as? String)?.trimmedNonEmpty ?? id, command: command)
        icon = wire["icon"] as? String ?? "play"
        runOnWorktreeCreate = wire["runOnWorktreeCreate"] as? Bool ?? false
        runOnSettle = wire["runOnSettle"] as? Bool ?? false
        stopOnSettle = wire["stopOnSettle"] as? Bool ?? false
        runAsCheck = wire["runAsCheck"] as? Bool ?? false
        checkInSharedCheckout = wire["checkInSharedCheckout"] as? Bool ?? false
        runAsync = wire["async"] as? Bool
        previewURL = (wire["previewUrl"] as? String)?.trimmedNonEmpty
        autoOpenPreview = wire["autoOpenPreview"] as? Bool ?? false
        preservedJSON = LiveGoatCoreClientProjections.encodeJSON(wire)
    }

    var wire: [String: Any] {
        let stored = preservedJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        var out = stored ?? [:]
        out["id"] = id
        out["name"] = name
        out["command"] = command
        out["icon"] = icon
        out["runOnWorktreeCreate"] = runOnWorktreeCreate
        // A switch that is off is left out unless the computer wrote it.
        func put(_ key: String, _ on: Bool) {
            if on || stored?[key] != nil { out[key] = on }
        }
        put("runOnSettle", runOnSettle)
        put("stopOnSettle", stopOnSettle)
        put("runAsCheck", runAsCheck)
        put("checkInSharedCheckout", checkInSharedCheckout)
        put("autoOpenPreview", autoOpenPreview)
        out["async"] = runAsync
        out["previewUrl"] = previewURL
        return out
    }
}

extension SettingsProjectMemberRoot {
    init?(wire: [String: Any]) {
        guard let path = (wire["path"] as? String)?.trimmedNonEmpty else { return nil }
        self.init(
            id: wire["id"] as? String ?? path, path: path, label: wire["label"] as? String ?? "",
            isGit: wire["isGit"] as? Bool ?? false, isPrimary: wire["primary"] as? Bool ?? false
        )
        preservedJSON = LiveGoatCoreClientProjections.encodeJSON(wire)
    }

    /// The IDs of the actions only this folder has.
    var ownScriptIDs: [String] {
        let stored = preservedJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        return (stored?["scripts"] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String }
    }

    /// `TaskFolderMemberInput`: the host keeps the ID, label, actions and secrets of a folder it knows by its path, so only a
    /// folder that moved has to bring its own. A name the host made from the old folder is made again from the new one.
    var wire: [String: Any] {
        var out: [String: Any] = ["path": path]
        if isPrimary { out["primary"] = true }
        if let stored = preservedJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject), let old = stored["path"] as? String, old != path {
            for key in ["id", "scripts", "secrets"] { out[key] = stored[key] }
            if !label.isEmpty, label != old.split(whereSeparator: { "/\\".contains($0) }).last.map(String.init) { out["label"] = label }
        }
        return out
    }
}

extension SettingsProjectPatch {
    var wireFields: [String: Any] {
        switch self {
        case .defaultModel(let model): return ["defaultModelSelection": model?.wire ?? NSNull()]
        case .threadEnvMode(let mode): return ["defaultThreadEnvMode": mode == .inherit ? NSNull() : mode.rawValue as Any]
        case .autoPull(let on): return ["autoPull": on]
        case .icon(let icon): return ["projectIcon": icon?.wire ?? NSNull()]
        case .scripts(let scripts): return ["scripts": scripts.map(\.wire)]
        case .memberRoots(let roots): return ["memberRoots": roots.map(\.wire)]
        case .workspaceRoot(let path, let roots):
            guard !roots.isEmpty else { return ["workspaceRoot": path] }
            return ["workspaceRoot": path, "memberRoots": roots.map(\.wire)]
        }
    }
}
