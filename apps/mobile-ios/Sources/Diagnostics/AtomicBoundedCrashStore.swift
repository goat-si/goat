import Foundation
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif

/// Thread-safe, atomic, iCloud-excluded, corruption-resilient local crash report ring store.
///
/// - Stores at most `config.maxReports` (default 5) UTF-8 JSON files under
///   `Library/Caches/CrashReports` (or a test-supplied directory), each strictly
///   `<= config.maxReportBytes` (default 64 KiB).
/// - Performs zero disk I/O during initialization; storage directory resolution happens lazily.
/// - Marks both the `CrashReports` directory and every persisted report file with
///   `URLResourceValues.isExcludedFromBackup = true` (and iOS `completeUntilFirstUserAuthentication`
///   file protection) before atomic publication.
/// - Enforces strict report-ID allowlisting, `O_NOFOLLOW` + `lstat` symlink rejection, canonical
///   containment, bounded reads (no unbounded `Data(contentsOf:)`), and atomic temp-file +
///   `fsync` + `rename` publication.
public final class AtomicBoundedCrashStore: @unchecked Sendable {
    public static let crashReportsDirectoryName = "CrashReports"
    private static let filePrefix = "crash-"
    private static let jsonSuffix = ".json"
    private static let tempSuffix = ".tmp"

    public let config: CrashCaptureConfig
    private let storeDirectoryProvider: @Sendable () -> URL?
    private let lock = NSLock()

    public init(
        storeDirectoryProvider: @escaping @Sendable () -> URL?,
        config: CrashCaptureConfig = CrashCaptureConfig()
    ) {
        self.storeDirectoryProvider = storeDirectoryProvider
        self.config = config
    }

    /// Creates a store lazily targeting `Library/Caches/CrashReports` with zero init disk I/O.
    public static func makeDefault(
        config: CrashCaptureConfig = CrashCaptureConfig()
    ) -> AtomicBoundedCrashStore {
        AtomicBoundedCrashStore(
            storeDirectoryProvider: {
                FileManager.default
                    .urls(for: .cachesDirectory, in: .userDomainMask)
                    .first?
                    .appendingPathComponent(crashReportsDirectoryName, isDirectory: true)
            },
            config: config
        )
    }

    /// Atomically persists `report` (enforcing the 64 KiB UTF-8 budget, iCloud backup exclusion,
    /// and 5-report newest-first ring eviction). Fails closed (returns `nil`) on invalid IDs,
    /// symlink violations, or locked-device/permission errors without throwing.
    @discardableResult
    public func save(_ report: CrashReport) -> CrashReport? {
        guard CrashReport.isValidReportId(report.id) else { return nil }
        return lock.withLock {
            guard let canonicalDir = resolveVerifiedDirectoryLocked(createIfMissing: true) else {
                return nil
            }
            guard let (boundedReport, data) = CrashReport.enforceByteBudget(
                report,
                maxBytes: config.maxReportBytes
            ), data.count <= config.maxReportBytes else {
                return nil
            }

            let targetURL = canonicalDir.appendingPathComponent(
                Self.fileName(for: boundedReport.id),
                isDirectory: false
            )
            guard isSafelyContainedName(in: canonicalDir, candidateURL: targetURL),
                  !PosixFileOps.isDirectory(path: targetURL.path) else {
                return nil
            }

            let tempName = ".\(boundedReport.id).\(UUID().uuidString)\(Self.tempSuffix)"
            let tempURL = canonicalDir.appendingPathComponent(tempName, isDirectory: false)
            guard isSafelyContainedName(in: canonicalDir, candidateURL: tempURL) else {
                return nil
            }

            var published = false
            defer {
                if !published {
                    PosixFileOps.unlinkFile(path: tempURL.path)
                }
            }

            guard PosixFileOps.writeExclusiveNewFile(path: tempURL.path, data: data) else {
                return nil
            }

            // Apply iCloud backup exclusion and iOS file protection BEFORE atomic rename so the
            // published report never exists on disk without backup exclusion.
            guard applyStorageAttributes(to: tempURL) else {
                return nil
            }

            guard PosixFileOps.atomicRename(from: tempURL.path, to: targetURL.path) else {
                return nil
            }
            published = true

            cleanupAndEvictLocked(in: canonicalDir)
            return boundedReport
        }
    }

    /// Returns all valid persisted reports ordered newest-first by `(timestampMs, id)`.
    /// Corrupt, malformed, symlinked, or oversized files are skipped without throwing.
    public func listReports() -> [CrashReport] {
        lock.withLock {
            guard let canonicalDir = resolveVerifiedDirectoryLocked(createIfMissing: false) else {
                return []
            }
            return scanDirectoryLocked(in: canonicalDir).valid
                .sorted(by: Self.isNewerEntry)
                .map(\.report)
        }
    }

    /// Reads a single report by strictly validated `reportId`, or `nil` if missing/corrupt/invalid.
    public func readReport(id reportId: String) -> CrashReport? {
        guard CrashReport.isValidReportId(reportId) else { return nil }
        return lock.withLock {
            guard let canonicalDir = resolveVerifiedDirectoryLocked(createIfMissing: false) else {
                return nil
            }
            let targetURL = canonicalDir.appendingPathComponent(
                Self.fileName(for: reportId),
                isDirectory: false
            )
            guard isSafelyContainedExistingRegularFile(in: canonicalDir, candidateURL: targetURL),
                  let parsed = readBoundedReportFile(at: targetURL),
                  parsed.id == reportId else {
                return nil
            }
            return parsed
        }
    }

    /// Full reverse state: deletes every contained regular file (valid reports, corrupt files,
    /// and temp files) in the store directory.
    @discardableResult
    public func clearAll() -> Int {
        lock.withLock {
            guard let canonicalDir = resolveVerifiedDirectoryLocked(createIfMissing: false) else {
                return 0
            }
            let fileManager = FileManager.default
            guard let names = try? fileManager.contentsOfDirectory(atPath: canonicalDir.path) else {
                return 0
            }
            var deleted = 0
            for name in names {
                guard !name.isEmpty, name != ".", name != "..", !name.contains("/") else {
                    continue
                }
                let candidateURL = canonicalDir.appendingPathComponent(name, isDirectory: false)
                guard !PosixFileOps.isSymbolicLink(path: candidateURL.path),
                      PosixFileOps.isRegularFile(path: candidateURL.path),
                      isSafelyContainedName(in: canonicalDir, candidateURL: candidateURL) else {
                    continue
                }
                if PosixFileOps.unlinkFile(path: candidateURL.path) {
                    deleted += 1
                }
            }
            return deleted
        }
    }

    /// Resolves the canonical store directory URL if it currently exists and passes symlink checks.
    /// Useful for verifying backup-exclusion attributes in tests without creating the directory.
    public func existingStoreDirectoryURL() -> URL? {
        lock.withLock {
            resolveVerifiedDirectoryLocked(createIfMissing: false)
        }
    }

    // MARK: - Directory & Containment Verification

    private func resolveVerifiedDirectoryLocked(createIfMissing: Bool) -> URL? {
        guard let rawDir = storeDirectoryProvider() else { return nil }
        let standardizedRaw = rawDir.standardizedFileURL

        // Reject if the target store path itself is a symlink.
        if PosixFileOps.isSymbolicLink(path: standardizedRaw.path) {
            return nil
        }

        let fileManager = FileManager.default
        let exists = PosixFileOps.pathExistsNoFollow(path: standardizedRaw.path)
        if !exists {
            guard createIfMissing else { return nil }
            // Reject if any immediate parent leaf is a symlink only if the parent itself was swapped;
            // allow standard platform aliases like /var -> /private/var by verifying canonical path below.
            do {
                #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
                let attrs: [FileAttributeKey: Any] = [
                    .protectionKey: FileProtectionType.completeUntilFirstUserAuthentication,
                ]
                try fileManager.createDirectory(
                    at: standardizedRaw,
                    withIntermediateDirectories: true,
                    attributes: attrs
                )
                #else
                try fileManager.createDirectory(
                    at: standardizedRaw,
                    withIntermediateDirectories: true
                )
                #endif
            } catch {
                return nil
            }
        }

        // Verify the resolved directory is a real directory and NOT a symlink.
        guard !PosixFileOps.isSymbolicLink(path: standardizedRaw.path),
              PosixFileOps.isDirectory(path: standardizedRaw.path) else {
            return nil
        }

        let canonicalDir = standardizedRaw.resolvingSymlinksInPath().standardizedFileURL
        guard !PosixFileOps.isSymbolicLink(path: canonicalDir.path),
              PosixFileOps.isDirectory(path: canonicalDir.path) else {
            return nil
        }

        if createIfMissing {
            guard applyStorageAttributes(to: canonicalDir) else {
                return nil
            }
        }

        return canonicalDir
    }

    private func applyStorageAttributes(to url: URL) -> Bool {
        var mutableURL = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        do {
            try mutableURL.setResourceValues(values)
            #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
            try FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
                ofItemAtPath: mutableURL.path
            )
            #endif
            return true
        } catch {
            return false
        }
    }

    private func isSafelyContainedName(in canonicalDir: URL, candidateURL: URL) -> Bool {
        let standardized = candidateURL.standardizedFileURL
        guard standardized.deletingLastPathComponent().path == canonicalDir.path else {
            return false
        }
        let leaf = standardized.lastPathComponent
        guard !leaf.isEmpty, leaf != ".", leaf != "..", !leaf.contains("/") else {
            return false
        }
        if PosixFileOps.isSymbolicLink(path: standardized.path) {
            return false
        }
        return true
    }

    private func isSafelyContainedExistingRegularFile(in canonicalDir: URL, candidateURL: URL) -> Bool {
        guard isSafelyContainedName(in: canonicalDir, candidateURL: candidateURL),
              PosixFileOps.isRegularFile(path: candidateURL.path) else {
            return false
        }
        let resolved = candidateURL.resolvingSymlinksInPath().standardizedFileURL
        return resolved.deletingLastPathComponent().path == canonicalDir.path
            && resolved.lastPathComponent == candidateURL.lastPathComponent
    }

    // MARK: - Scan, Bounded Read & Eviction

    private struct StoredEntry {
        let url: URL
        let report: CrashReport
    }

    private struct DirectoryScan {
        let valid: [StoredEntry]
        let corruptJSON: [URL]
        let staleTemp: [URL]
    }

    private func cleanupAndEvictLocked(in canonicalDir: URL) {
        let scan = scanDirectoryLocked(in: canonicalDir)
        for stale in scan.staleTemp {
            PosixFileOps.unlinkFile(path: stale.path)
        }
        for corrupt in scan.corruptJSON {
            PosixFileOps.unlinkFile(path: corrupt.path)
        }
        let sorted = scan.valid.sorted(by: Self.isNewerEntry)
        if sorted.count > config.maxReports {
            for evicted in sorted.dropFirst(config.maxReports) {
                PosixFileOps.unlinkFile(path: evicted.url.path)
            }
        }
    }

    private func scanDirectoryLocked(in canonicalDir: URL) -> DirectoryScan {
        guard let allNames = try? FileManager.default.contentsOfDirectory(atPath: canonicalDir.path) else {
            return DirectoryScan(valid: [], corruptJSON: [], staleTemp: [])
        }
        var valid: [StoredEntry] = []
        var corruptJSON: [URL] = []
        var staleTemp: [URL] = []

        for name in allNames.prefix(config.maxDirScanEntries) {
            guard !name.isEmpty, name != ".", name != "..", !name.contains("/") else {
                continue
            }
            let fileURL = canonicalDir.appendingPathComponent(name, isDirectory: false)
            guard isSafelyContainedExistingRegularFile(in: canonicalDir, candidateURL: fileURL) else {
                continue
            }
            if name.hasSuffix(Self.tempSuffix) {
                staleTemp.append(fileURL)
            } else if name.hasSuffix(Self.jsonSuffix) {
                if let report = readBoundedReportFile(at: fileURL),
                   name == Self.fileName(for: report.id) {
                    valid.append(StoredEntry(url: fileURL, report: report))
                } else {
                    corruptJSON.append(fileURL)
                }
            }
        }
        return DirectoryScan(valid: valid, corruptJSON: corruptJSON, staleTemp: staleTemp)
    }

    private func readBoundedReportFile(at url: URL) -> CrashReport? {
        guard let data = PosixFileOps.readBoundedRegularFile(
            path: url.path,
            maxBytes: config.maxReportBytes
        ) else {
            return nil
        }
        return CrashReport.decodeJSONData(data)
    }

    private static func fileName(for id: String) -> String {
        "\(filePrefix)\(id)\(jsonSuffix)"
    }

    private static func isNewerEntry(_ lhs: StoredEntry, _ rhs: StoredEntry) -> Bool {
        if lhs.report.timestampMs != rhs.report.timestampMs {
            return lhs.report.timestampMs > rhs.report.timestampMs
        }
        return lhs.report.id > rhs.report.id
    }
}

// MARK: - TOCTOU-Safe POSIX File Operations

private enum PosixFileOps {
    static func lstatInfo(path: String) -> stat? {
        var st = stat()
        guard path.withCString({ lstat($0, &st) }) == 0 else {
            return nil
        }
        return st
    }

    static func pathExistsNoFollow(path: String) -> Bool {
        lstatInfo(path: path) != nil
    }

    static func isSymbolicLink(path: String) -> Bool {
        guard let st = lstatInfo(path: path) else { return false }
        return (st.st_mode & S_IFMT) == S_IFLNK
    }

    static func isDirectory(path: String) -> Bool {
        guard let st = lstatInfo(path: path) else { return false }
        return (st.st_mode & S_IFMT) == S_IFDIR
    }

    static func isRegularFile(path: String) -> Bool {
        guard let st = lstatInfo(path: path) else { return false }
        return (st.st_mode & S_IFMT) == S_IFREG
    }

    @discardableResult
    static func unlinkFile(path: String) -> Bool {
        path.withCString { unlink($0) } == 0
    }

    static func atomicRename(from sourcePath: String, to targetPath: String) -> Bool {
        sourcePath.withCString { src in
            targetPath.withCString { dst in
                rename(src, dst) == 0
            }
        }
    }

    /// Creates a brand-new regular file (`O_CREAT | O_EXCL | O_NOFOLLOW`, mode `0600`),
    /// writes all bytes, and `fsync`s the descriptor before closing.
    static func writeExclusiveNewFile(path: String, data: Data) -> Bool {
        let fd = path.withCString { cPath in
            open(cPath, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, mode_t(0o600))
        }
        guard fd >= 0 else { return false }
        defer { _ = close(fd) }

        let wroteAll: Bool = data.withUnsafeBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else {
                return rawBuffer.isEmpty
            }
            var offset = 0
            while offset < rawBuffer.count {
                let written = write(fd, base.advanced(by: offset), rawBuffer.count - offset)
                if written < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                if written == 0 {
                    return false
                }
                offset += written
            }
            return true
        }
        guard wroteAll else { return false }
        // Best-effort fsync to ensure durability before atomic rename.
        _ = fsync(fd)
        return true
    }

    /// Opens an existing file without following symlinks (`O_RDONLY | O_NOFOLLOW`), verifies
    /// via `fstat` that it is a regular file with `0 < st_size <= maxBytes`, and reads at most
    /// `maxBytes` bytes into memory.
    static func readBoundedRegularFile(path: String, maxBytes: Int) -> Data? {
        guard maxBytes > 0 else { return nil }
        let fd = path.withCString { cPath in
            open(cPath, O_RDONLY | O_NOFOLLOW)
        }
        guard fd >= 0 else { return nil }
        defer { _ = close(fd) }

        var st = stat()
        guard fstat(fd, &st) == 0 else { return nil }
        guard (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        guard st.st_size > 0, st.st_size <= Int64(maxBytes) else { return nil }

        var data = Data()
        data.reserveCapacity(min(Int(st.st_size), maxBytes))
        var chunk = [UInt8](repeating: 0, count: 4096)

        while true {
            let bytesRead: Int = chunk.withUnsafeMutableBytes { rawBuffer in
                guard let base = rawBuffer.baseAddress else { return -1 }
                return read(fd, base, rawBuffer.count)
            }
            if bytesRead < 0 {
                if errno == EINTR { continue }
                return nil
            }
            if bytesRead == 0 {
                break
            }
            if data.count + bytesRead > maxBytes {
                return nil
            }
            data.append(contentsOf: chunk[0..<bytesRead])
        }
        return data.isEmpty ? nil : data
    }
}
