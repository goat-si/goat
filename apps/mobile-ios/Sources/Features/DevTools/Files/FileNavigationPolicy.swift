import Foundation

enum FileNavigationDecision: Equatable {
    case allow, openPDF, openExternal, block
}

/// Navigation gate corresponding to WorkspaceFileWebPreview.tsx:19-87.
enum FileNavigationPolicy {
    static func allowsExternal(_ raw: String) -> Bool {
        guard raw == raw.trimmingCharacters(in: .whitespacesAndNewlines), let parsed = parse(raw),
              let scheme = parsed.scheme?.lowercased() else { return false }
        return raw.lowercased().hasPrefix("\(scheme)://")
    }

    static func sandboxedLocalFileURL(for url: URL) -> URL? {
        parseSandboxedFile(url.absoluteString)
    }

    /// `isTap` is true for a link the person tapped. A downloaded page may leave for the web only that way: a script or a
    /// redirect in it never opens anything.
    static func evaluate(_ raw: String, initial: String, isTopFrame: Bool, isTap: Bool = false) -> FileNavigationDecision {
        guard !raw.isEmpty else { return .block }
        if raw.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first == "about:blank" {
            return .allow
        }
        if initial.lowercased().hasPrefix("file:") {
            if isTap, isTopFrame, parse(raw)?.scheme?.lowercased() == "https", allowsExternal(raw), parseSandboxedFile(initial) != nil {
                return .openExternal
            }
            guard let sourceFile = parseSandboxedFile(initial),
                  let targetFile = parseSandboxedFile(raw),
                  sourceFile == targetFile else {
                return .block
            }
            return .allow
        }
        guard let source = parse(initial), let target = parse(raw) else { return .block }
        let sourceScheme = source.scheme!.lowercased()
        let targetScheme = target.scheme!.lowercased()
        let sameOrigin = sourceScheme == targetScheme && source.host!.lowercased() == target.host!.lowercased()
            && (source.port ?? defaultPort(sourceScheme)) == (target.port ?? defaultPort(targetScheme))
        if sameOrigin {
            var sourceURL = source
            var targetURL = target
            sourceURL.fragment = nil
            targetURL.fragment = nil
            if sourceURL.url?.absoluteString == targetURL.url?.absoluteString { return .allow }
            let path = normalizedPath(target.percentEncodedPath)
            if path.hasPrefix("/api/assets/") {
                if isTopFrame && path.lowercased().hasSuffix(".pdf") { return .openPDF }
                return .allow
            }
            return .block
        }
        if isTopFrame && targetScheme == "https" && allowsExternal(raw) { return .openExternal }
        return .block
    }

    private static func defaultPort(_ scheme: String) -> Int { scheme == "https" ? 443 : 80 }

    private static func normalizedPath(_ path: String) -> String {
        var segments: [Substring] = []
        for segment in path.split(separator: "/", omittingEmptySubsequences: false) {
            let dot = String(segment).replacingOccurrences(of: "%2e", with: ".", options: .caseInsensitive)
            if dot == "." { continue }
            if dot == ".." {
                if segments.count > 1 { segments.removeLast() }
            } else {
                segments.append(segment)
            }
        }
        return segments.joined(separator: "/")
    }

    private static func parse(_ raw: String) -> URLComponents? {
        guard !raw.isEmpty, !raw.unicodeScalars.contains(where: { $0.value <= 0x1f || $0.value == 0x7f }),
              let components = URLComponents(string: raw),
              let scheme = components.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = components.host, !host.isEmpty, components.user == nil, components.password == nil,
              components.url != nil else { return nil }
        return components
    }

    /// Admits only a single regular file strictly inside `FileManager.default.temporaryDirectory`
    /// (temp Pen workspace downloads), rejecting traversal segments, symlink escapes, remote hosts,
    /// query strings, and directories.
    private static func parseSandboxedFile(_ raw: String) -> URL? {
        guard !raw.isEmpty, !raw.unicodeScalars.contains(where: { $0.value <= 0x1f || $0.value == 0x7f }),
              var components = URLComponents(string: raw),
              components.scheme?.lowercased() == "file",
              (components.host ?? "").isEmpty,
              components.user == nil,
              components.password == nil,
              components.query == nil else {
            return nil
        }
        let encodedPathLower = components.percentEncodedPath.lowercased()
        if encodedPathLower.contains("%00") || encodedPathLower.contains("%2f") || encodedPathLower.contains("%5c") {
            return nil
        }
        let rawSegments = components.percentEncodedPath.split(separator: "/", omittingEmptySubsequences: false)
        for segment in rawSegments {
            let decoded = String(segment).replacingOccurrences(of: "%2e", with: ".", options: .caseInsensitive)
            if decoded == ".." {
                return nil
            }
        }
        components.fragment = nil
        guard let fileURL = components.url, fileURL.isFileURL, !fileURL.hasDirectoryPath else {
            return nil
        }
        let resolvedFile = fileURL.resolvingSymlinksInPath().standardizedFileURL
        let tempRoot = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().standardizedFileURL
        let tempPrefix = tempRoot.path.hasSuffix("/") ? tempRoot.path : tempRoot.path + "/"
        guard resolvedFile.path.hasPrefix(tempPrefix), resolvedFile.path != tempPrefix else {
            return nil
        }
        var isDirectory: ObjCBool = false
        if FileManager.default.fileExists(atPath: resolvedFile.path, isDirectory: &isDirectory), isDirectory.boolValue {
            return nil
        }
        return resolvedFile
    }
}
