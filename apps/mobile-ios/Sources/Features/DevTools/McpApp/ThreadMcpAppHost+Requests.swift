import Foundation

/// The app's requests (RN `handleRequest`, `client-runtime/src/mcpApps/host.ts:222-375`) and the shapes they carry.
extension ThreadMcpAppHost {
    func handleRequest(id: Any, method: String, params: [String: Any]) {
        switch method {
        case "ui/initialize":
            let declared = (params["appCapabilities"] as? [String: Any])?["availableDisplayModes"] as? [Any]
            appDisplayModes = declared?.compactMap { $0 as? String }
            let context = options.hostContext()
            recordSentContext(context)
            let requested = params["protocolVersion"] as? String
            respond(id, [
                "protocolVersion": requested == Self.protocolVersion ? requested ?? Self.protocolVersion : Self.protocolVersion,
                "hostInfo": ["name": "goat2", "version": options.hostVersion],
                "hostCapabilities": [
                    "openLinks": [String: Any](),
                    "serverTools": [String: Any](),
                    "serverResources": [String: Any](),
                    "logging": [String: Any](),
                    "message": ["text": [String: Any]()],
                    "updateModelContext": ["text": [String: Any](), "structuredContent": [String: Any]()],
                    "downloadFile": [String: Any](),
                    "sandbox": options.sandbox,
                ] as [String: Any],
                "hostContext": context,
            ])
        case "ping":
            respond(id, [String: Any]())
        case "tools/call":
            // A missing or null argument object is empty (RN `params.arguments ?? {}`, `host.ts:261`).
            let raw = params["arguments"]
            let arguments: Any = raw == nil || raw is NSNull ? [String: Any]() : raw as Any
            guard let name = params["name"] as? String, !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let object = arguments as? [String: Any] else {
                fail(id, -32602, "tools/call needs a tool name and object arguments.")
                return
            }
            let callTool = options.callTool
            answer(id) { Self.normalizedToolResult(try await callTool(name, object)) }
        case "resources/read":
            guard let uri = params["uri"] as? String, !uri.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                fail(id, -32602, "resources/read needs a uri.")
                return
            }
            let readResource = options.readResource
            answer(id) { try await readResource(uri) }
        case "ui/open-link":
            guard let url = params["url"] as? String, url.range(of: "^https?://", options: [.regularExpression, .caseInsensitive]) != nil else {
                fail(id, -32602, "Only http(s) links can be opened.")
                return
            }
            let openLink = options.openLink
            answer(id) {
                try await openLink(url)
                return [String: Any]()
            }
        case "ui/message":
            let blocks: [Any] = (params["content"] as? [Any]) ?? [params["content"] as Any]
            let texts = blocks.map { block -> String? in
                guard let block = block as? [String: Any], block["type"] as? String == "text" else { return nil }
                return block["text"] as? String
            }
            guard params["role"] as? String == "user", !texts.isEmpty, !texts.contains(where: { $0 == nil }) else {
                fail(id, -32602, "Only text messages from the user role are supported.")
                return
            }
            let text = texts.compactMap { $0 }.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else {
                fail(id, -32602, "ui/message needs non-empty text.")
                return
            }
            let sendMessage = options.sendMessage
            answer(id) {
                try await sendMessage(text)
                return [String: Any]()
            }
        case "ui/request-display-mode":
            let context = options.hostContext()
            let current = context["displayMode"] as? String ?? ThreadMcpAppDisplayMode.inline.rawValue
            let available = context["availableDisplayModes"] as? [String] ?? []
            // A mode the host lacks or the app did not declare leaves the current one.
            guard let raw = params["mode"] as? String, let mode = ThreadMcpAppDisplayMode(rawValue: raw),
                  available.contains(raw), appDisplayModes.map({ $0.contains(raw) }) ?? true, raw != current else {
                respond(id, ["mode": current])
                return
            }
            // Only the person's tap may take over the screen (RN McpAppWebView.tsx:570-577).
            guard mode != .fullscreen || options.isUserActive() else {
                respond(id, ["mode": current])
                return
            }
            let requestDisplayMode = options.requestDisplayMode
            answer(id) { ["mode": try await requestDisplayMode(mode).rawValue] }
        case "ui/update-model-context":
            let content = params["content"]
            let structured = params["structuredContent"]
            if (content != nil && !(content is [Any])) || (structured != nil && !(structured is [String: Any])) {
                fail(id, -32602, "Model context needs content blocks or an object of structured content.")
                return
            }
            let update = options.updateModelContext
            let blocks = content as? [Any]
            let object = structured as? [String: Any]
            answer(id) {
                try await update(blocks, object)
                return [String: Any]()
            }
        case "ui/download-file":
            guard let files = Self.downloads(params["contents"]) else {
                fail(id, -32602, "ui/download-file needs embedded resources or resource links.")
                return
            }
            let downloadFile = options.downloadFile
            answer(id) {
                do {
                    try await downloadFile(files)
                    return [String: Any]()
                } catch is ThreadMcpAppHostRefusal {
                    return ["isError": true]
                }
            }
        default:
            fail(id, -32601, "Method not found: \(method)")
        }
    }

    // MARK: Shapes

    private static let contentBlockStringFields: [String: [String]] = [
        "text": ["text"], "image": ["data", "mimeType"], "audio": ["data", "mimeType"], "resource_link": ["uri", "name"],
    ]

    /// RN `isMcpContentBlock` (`host.ts:135-152`).
    static func isContentBlock(_ value: Any) -> Bool {
        guard let block = value as? [String: Any], let type = block["type"] as? String else { return false }
        if type == "resource" {
            guard let resource = block["resource"] as? [String: Any], resource["uri"] is String else { return false }
            return resource["text"] is String || resource["blob"] is String
        }
        guard let fields = contentBlockStringFields[type] else { return false }
        return fields.allSatisfy { block[$0] is String }
    }

    /// RN `normalizeMcpAppToolResult` (`host.ts:154-170`): the MCP Apps SDK rejects a whole result over a null field or an
    /// unknown block, so those go.
    static func normalizedToolResult(_ result: [String: Any]) -> [String: Any] {
        var normalized: [String: Any] = ["content": (result["content"] as? [Any] ?? []).filter(isContentBlock)]
        if let structured = result["structuredContent"] as? [String: Any] { normalized["structuredContent"] = structured }
        if (result["isError"] as? NSNumber).map({ CFGetTypeID($0) == CFBooleanGetTypeID() && $0.boolValue }) == true {
            normalized["isError"] = true
        }
        if let meta = result["_meta"] as? [String: Any] { normalized["_meta"] = meta }
        return normalized
    }

    /// RN `mcpResourceBytes` (`host.ts:57-65`).
    static func resourceBytes(_ content: Any?) -> Data? {
        guard let content = content as? [String: Any] else { return nil }
        if let text = content["text"] as? String { return Data(text.utf8) }
        if let blob = content["blob"] as? String { return Data(base64Encoded: blob) }
        return nil
    }

    static let maxDownloadName = 200

    /// RN `downloadName` (`host.ts:494-510`): the given name or the URI's last path part, with path and control characters
    /// replaced, at most 200 characters.
    static func downloadName(uri: Any?, name: Any?) -> String {
        let raw: String
        if let name = name as? String, !name.trimmingCharacters(in: .whitespaces).isEmpty {
            raw = name
        } else if let uri = uri as? String {
            let path = uri.split(omittingEmptySubsequences: false) { $0 == "?" || $0 == "#" }.first.map(String.init) ?? ""
            raw = path.split(separator: "/").last.map(String.init) ?? "download"
        } else {
            raw = "download"
        }
        var result = ""
        for character in raw {
            let replaced: String = "\\/:*?\"<>|".contains(character) || (character.unicodeScalars.first?.value ?? 32) < 32
                ? "-" : String(character)
            if result.utf16.count + replaced.utf16.count > maxDownloadName { break }
            result += replaced
        }
        return result.isEmpty ? "download" : result
    }

    /// RN `readDownloads` (`host.ts:512-539`): every entry an embedded resource with bytes or a resource link, or nothing.
    static func downloads(_ contents: Any?) -> [ThreadMcpAppDownload]? {
        guard let entries = contents as? [Any], !entries.isEmpty else { return nil }
        var files: [ThreadMcpAppDownload] = []
        for entry in entries {
            guard let entry = entry as? [String: Any] else { return nil }
            if entry["type"] as? String == "resource", let resource = entry["resource"] as? [String: Any] {
                guard let bytes = resourceBytes(resource) else { return nil }
                files.append(ThreadMcpAppDownload(
                    name: downloadName(uri: resource["uri"], name: resource["name"]),
                    mimeType: resource["mimeType"] as? String ?? "application/octet-stream",
                    source: .embedded(bytes)
                ))
            } else if entry["type"] as? String == "resource_link", let uri = entry["uri"] as? String {
                files.append(ThreadMcpAppDownload(
                    name: downloadName(uri: uri, name: entry["name"]), mimeType: entry["mimeType"] as? String, source: .link(uri: uri)
                ))
            } else {
                return nil
            }
        }
        return files
    }
}
