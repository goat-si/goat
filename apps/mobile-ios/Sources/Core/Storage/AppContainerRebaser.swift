import Foundation

/// Rebases persisted React Native `Documents/t3-composer-attachments/` attachment URIs across
/// iOS app container UUID rotations (exact Swift port of `apps/mobile/src/lib/composerAttachmentFiles.ts`).
public enum AppContainerRebaser {
    public static let composerAttachmentDirectory = "t3-composer-attachments"

    private struct OwnedFileLocation {
        let documentPath: String
        let fileName: String
    }

    /// Resolves an owned composer attachment URI against the current `Documents` directory URI.
    ///
    /// - Returns the rebased `file://` URI string if the input is an owned attachment under the same
    ///   Documents path OR a UUID-prefixed generated attachment whose iOS container UUID rotated.
    /// - Returns `nil` for picker/other-app URIs, non-`file:` URIs, traversal attempts (`..`),
    ///   NUL bytes, backslashes, query/fragment components, or non-generated filenames from a different container.
    public static func resolveOwnedComposerAttachmentFileURI(
        _ uriString: String,
        currentDocumentsDirectoryURI: String
    ) -> String? {
        guard let location = ownedFileLocation(uriString),
              let rawDocumentPath = normalizedFileURIPath(currentDocumentsDirectoryURI)
        else {
            return nil
        }

        let documentPath = stripTrailingSlashes(rawDocumentPath)
        guard !documentPath.isEmpty else { return nil }

        if location.documentPath != documentPath {
            guard let currentPrefix = iOSContainerPrefix(in: documentPath),
                  let legacyPrefix = iOSContainerPrefix(in: location.documentPath),
                  currentPrefix == legacyPrefix,
                  isGeneratedFileName(location.fileName)
            else {
                return nil
            }
        }

        guard let encodedName = encodePathComponent(location.fileName) else {
            return nil
        }
        guard var components = URLComponents(string: currentDocumentsDirectoryURI),
              components.scheme?.lowercased() == "file"
        else {
            return nil
        }
        let baseRawPath = stripTrailingSlashes(components.percentEncodedPath)
        if (components.host ?? "").lowercased() == "localhost" {
            components.host = ""
        }
        components.percentEncodedPath = "\(baseRawPath)/\(composerAttachmentDirectory)/\(encodedName)"
        components.query = nil
        components.fragment = nil
        return components.string
    }

    /// Convenience `URL` wrapper over `resolveOwnedComposerAttachmentFileURI(_:currentDocumentsDirectoryURI:)`.
    public static func rebase(
        uriString: String,
        currentDocumentsURL: URL
    ) -> URL? {
        guard let rebased = resolveOwnedComposerAttachmentFileURI(
            uriString,
            currentDocumentsDirectoryURI: currentDocumentsURL.absoluteString
        ) else {
            return nil
        }
        return URL(string: rebased)
    }

    /// Returns a canonical, container-UUID-independent reference key for owned generated attachments,
    /// matching `composerAttachmentFileReferenceKey` (`composerAttachmentFiles.ts:65-77`).
    public static func referenceKey(for uriString: String) -> String {
        guard let location = ownedFileLocation(uriString),
              let encodedName = encodePathComponent(location.fileName)
        else {
            return uriString
        }
        let documentPath: String
        if isGeneratedFileName(location.fileName),
           let containerPrefix = iOSContainerPrefix(in: location.documentPath) {
            documentPath = "\(containerPrefix)<app>/Documents"
        } else {
            documentPath = location.documentPath
        }
        return "file://\(documentPath)/\(composerAttachmentDirectory)/\(encodedName)"
    }

    // MARK: - Internal helpers

    private static func normalizedFileURIPath(_ uriString: String) -> String? {
        guard let components = URLComponents(string: uriString),
              components.scheme?.lowercased() == "file",
              components.query == nil,
              components.fragment == nil
        else {
            return nil
        }
        let host = (components.host ?? "").lowercased()
        guard host.isEmpty || host == "localhost" else {
            return nil
        }
        guard let decodedPath = components.percentEncodedPath.removingPercentEncoding else {
            return nil
        }
        if decodedPath.contains("\\") || decodedPath.contains("\0") {
            return nil
        }
        if decodedPath.split(separator: "/").contains("..") {
            return nil
        }
        if decodedPath.hasPrefix("/private/var/") {
            return String(decodedPath.dropFirst("/private".count))
        }
        return decodedPath
    }

    private static func ownedFileLocation(_ uriString: String) -> OwnedFileLocation? {
        guard let path = normalizedFileURIPath(uriString) else {
            return nil
        }
        let separator = "/\(composerAttachmentDirectory)/"
        guard let range = path.range(of: separator, options: .backwards) else {
            return nil
        }
        let fileName = String(path[range.upperBound...])
        if fileName.isEmpty || fileName == "." || fileName.contains("/") {
            return nil
        }
        let documentPath = String(path[..<range.lowerBound])
        return OwnedFileLocation(documentPath: documentPath, fileName: fileName)
    }

    private static func stripTrailingSlashes(_ path: String) -> String {
        var result = path
        while result.count > 1 && result.hasSuffix("/") {
            result.removeLast()
        }
        return result
    }

    private static func isGeneratedFileName(_ name: String) -> Bool {
        let pattern = /^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}-/
        return name.firstMatch(of: pattern) != nil
    }

    private static func iOSContainerPrefix(in documentPath: String) -> String? {
        let pattern = /^(.*\/Containers\/Data\/Application\/)[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}\/Documents$/
            .ignoresCase()
        guard let match = documentPath.firstMatch(of: pattern) else {
            return nil
        }
        return String(match.output.1)
    }

    private static func encodePathComponent(_ component: String) -> String? {
        // Matches JS `encodeURIComponent`: leaves unreserved characters RFC 3986 + !'()*~ unencoded.
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-_.!~*'()")
        return component.addingPercentEncoding(withAllowedCharacters: allowed)
    }
}
