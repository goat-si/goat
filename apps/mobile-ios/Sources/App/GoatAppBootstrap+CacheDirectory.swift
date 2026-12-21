import Foundation

extension GoatAppBootstrap {
    static func prepareConversationCacheDirectory(override: URL? = nil, fileManager: FileManager = .default) throws -> URL {
        let dir: URL
        if let override {
            dir = override
        } else {
            dir = try fileManager
                .url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
                .appendingPathComponent("goat-conversation-cache", isDirectory: true)
        }
        #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
        let attrs: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]
        try fileManager.createDirectory(at: dir, withIntermediateDirectories: true, attributes: attrs)
        try fileManager.setAttributes(attrs, ofItemAtPath: dir.path)
        #else
        try fileManager.createDirectory(at: dir, withIntermediateDirectories: true)
        #endif
        var dirValues = URLResourceValues()
        dirValues.isExcludedFromBackup = true
        var mutableDir = dir
        try mutableDir.setResourceValues(dirValues)

        for base in ["conversations.sqlite", "shell-store.sqlite"] {
            for suffix in ["", "-wal", "-shm"] {
                var fileURL = dir.appendingPathComponent(base + suffix)
                guard fileManager.fileExists(atPath: fileURL.path) else { continue }
                #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
                try fileManager.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: fileURL.path)
                #endif
                var fileValues = URLResourceValues()
                fileValues.isExcludedFromBackup = true
                try fileURL.setResourceValues(fileValues)
            }
        }
        return dir
    }
}
