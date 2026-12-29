import Compression
import SwiftUI

// MARK: - Reader

/// Limits shared with web, desktop and RN (packages/goat2-client/src/shared/zipArchiveSafety.ts).
enum ZipArchiveLimits {
    static let archiveBytes = 50 * 1024 * 1024
    static let entryPreviewBytes = 10 * 1024 * 1024
    static let entries = 2048
    static let ratio = 200
    static let ratioFloor = 64 * 1024
    static let pathLength = 1024
    static let depth = 32

    static func isBomb(compressed: Int, uncompressed: Int) -> Bool {
        guard uncompressed > 0 else { return false }
        guard compressed > 0 else { return true }
        return uncompressed > max(ratioFloor, compressed * ratio)
    }
}

struct ZipArchiveError: LocalizedError, Equatable {
    private let source: GoatL10nSourceText
    init(_ source: GoatL10nSourceText) { self.source = source }
    /// Looked up on every read, because the shared errors below outlive a change of language.
    var message: String { GoatL10n.sourceText(source) }
    var errorDescription: String? { message }

    static func == (left: Self, right: Self) -> Bool { left.source.text == right.source.text }

    static let tooLarge = ZipArchiveError("Preview limited to files under 50 MB.")
    static let unreadable = ZipArchiveError("This is not a readable ZIP archive.")
    static let damaged = ZipArchiveError("This ZIP directory is damaged.")
    static let zip64 = ZipArchiveError("Unsupported ZIP64 directory.")
    static let tooManyEntries = ZipArchiveError("This archive contains more than 2,048 entries.")
    static let expands = ZipArchiveError("The expanded archive exceeds the preview size or compression ratio limit.")
    static let damagedEntry = ZipArchiveError("This file is damaged inside the ZIP.")
    static let unknownMethod = ZipArchiveError("This file uses a compression method that cannot be opened here.")
    static let collision = ZipArchiveError("Archive contains duplicate or colliding entry paths.")
}

struct ZipArchiveEntry: Identifiable, Sendable, Equatable {
    let path: String
    let name: String
    let isDirectory: Bool
    let sizeBytes: Int
    let compressedBytes: Int
    let isEncrypted: Bool
    let method: Int
    let crc: UInt32
    let headerOffset: Int

    var id: String { path }
    var mimeType: String { DraftAttachmentMediaMIME.resolvedMimeType(rawMimeType: "", fileName: name) }
}

/// Reads a ZIP directory and expands one entry at a time. Port of checkZipDirectory
/// (packages/goat2-client/src/shared/zipDirectory.ts): every path, size and ratio is checked before anything expands.
struct ZipArchive: Sendable {
    let entries: [ZipArchiveEntry]
    private let data: Data

    var fileCount: Int { entries.count { !$0.isDirectory } }

    init(data source: Data) throws {
        guard source.count <= ZipArchiveLimits.archiveBytes else { throw ZipArchiveError.tooLarge }
        data = source.startIndex == 0 ? source : Data(source)
        entries = try Self.readDirectory(data)
    }

    private struct Directory { var start: Int; var end: Int; var base: Int }

    private static func u16(_ data: Data, _ at: Int) -> Int { Int(data[at]) | Int(data[at + 1]) << 8 }
    private static func u32(_ data: Data, _ at: Int) -> Int { u16(data, at) | u16(data, at + 2) << 16 }
    private static func u64(_ data: Data, _ at: Int) throws -> Int {
        let value = UInt64(u32(data, at)) | UInt64(u32(data, at + 4)) << 32
        guard value <= UInt64(Int32.max) else { throw ZipArchiveError.expands }
        return Int(value)
    }

    private static func locateDirectory(_ data: Data) throws -> Directory {
        guard data.count >= 22 else { throw ZipArchiveError.unreadable }
        for at in stride(from: data.count - 22, through: max(0, data.count - 65_557), by: -1) where u32(data, at) == 0x0605_4b50 {
            guard at + 22 + u16(data, at + 20) == data.count else { throw ZipArchiveError.unreadable }
            var count = u16(data, at + 10), size = u32(data, at + 12), offset = u32(data, at + 16), end = at
            if [4, 6, 8, 10].contains(where: { u16(data, at + $0) == 0xffff }) || size == 0xffff_ffff || offset == 0xffff_ffff {
                let locator = at - 20, record = locator - 56
                guard record >= 0, u32(data, locator) == 0x0706_4b50, u32(data, record) == 0x0606_4b50,
                      try u64(data, record + 4) == 44, u32(data, record + 16) == 0, u32(data, record + 20) == 0,
                      u32(data, locator + 4) == 0, u32(data, locator + 16) == 1, try u64(data, locator + 8) == record
                else { throw ZipArchiveError.zip64 }
                count = try u64(data, record + 32)
                size = try u64(data, record + 40)
                offset = try u64(data, record + 48)
                guard try u64(data, record + 24) == count, offset + size == record else { throw ZipArchiveError.damaged }
                end = record
            }
            guard count <= ZipArchiveLimits.entries else { throw ZipArchiveError.tooManyEntries }
            guard size <= end, offset <= end - size else { throw ZipArchiveError.damaged }
            return Directory(start: end - size, end: end, base: end - size - offset)
        }
        throw ZipArchiveError.unreadable
    }

    private static func readDirectory(_ data: Data) throws -> [ZipArchiveEntry] {
        let directory = try locateDirectory(data)
        var entries: [ZipArchiveEntry] = [], total = 0, at = directory.start
        while at < directory.end {
            guard at + 46 <= directory.end, u32(data, at) == 0x0201_4b50 else { throw ZipArchiveError.damaged }
            guard entries.count < ZipArchiveLimits.entries else { throw ZipArchiveError.tooManyEntries }
            let nameLength = u16(data, at + 28), extraLength = u16(data, at + 30)
            guard nameLength <= ZipArchiveLimits.pathLength else { throw ZipArchiveError("An archive path is too long to preview.") }
            let nameStart = at + 46, extraStart = nameStart + nameLength
            let next = extraStart + extraLength + u16(data, at + 32)
            guard next <= directory.end else { throw ZipArchiveError.damaged }
            // Unix type bits: symlink, FIFO, character and block device, socket.
            guard ![0o120000, 0o010000, 0o020000, 0o060000, 0o140000].contains(u32(data, at + 38) >> 16 & 0o170000) else {
                throw ZipArchiveError("Archive contains an unsupported symlink or special file entry.")
            }
            var fields = ExtraFields(uncompressed: u32(data, at + 24), compressed: u32(data, at + 20), offset: u32(data, at + 42))
            try fields.read(data, from: extraStart, to: extraStart + extraLength)
            let raw = ZipArchivePath.decode(data[nameStart..<extraStart])
            var checked = try ZipArchivePath.validate(raw)
            if let unicode = fields.unicodePath { checked = try ZipArchivePath.validate(unicode) }
            let method = u16(data, at + 10)
            if method == 0, fields.compressed != fields.uncompressed { throw ZipArchiveError.damaged }
            total += fields.uncompressed
            guard total <= ZipArchiveLimits.archiveBytes,
                  !ZipArchiveLimits.isBomb(compressed: fields.compressed, uncompressed: fields.uncompressed),
                  !ZipArchiveLimits.isBomb(compressed: data.count, uncompressed: total)
            else { throw ZipArchiveError.expands }
            entries.append(ZipArchiveEntry(
                path: checked.segments.joined(separator: "/"), name: checked.segments.last ?? "", isDirectory: checked.isDirectory,
                sizeBytes: fields.uncompressed, compressedBytes: fields.compressed, isEncrypted: u16(data, at + 8) & 1 != 0,
                method: method, crc: UInt32(u32(data, at + 16)), headerOffset: directory.base + fields.offset
            ))
            at = next
        }
        try ZipArchivePath.rejectCollisions(entries)
        return entries
    }

    /// ZIP64 sizes (0x0001) and the Info-ZIP Unicode path (0x7075).
    private struct ExtraFields {
        var uncompressed: Int, compressed: Int, offset: Int
        var unicodePath: String?

        mutating func read(_ data: Data, from start: Int, to end: Int) throws {
            let wide = (uncompressed == 0xffff_ffff, compressed == 0xffff_ffff, offset == 0xffff_ffff)
            var at = start
            while at + 4 <= end {
                let id = u16(data, at), body = at + 4, bodyEnd = body + u16(data, at + 2)
                guard bodyEnd <= end else { throw ZipArchiveError.damaged }
                if id == 0x0001 {
                    var cursor = body
                    func value() throws -> Int {
                        guard cursor + 8 <= bodyEnd else { throw ZipArchiveError.damaged }
                        defer { cursor += 8 }
                        return try u64(data, cursor)
                    }
                    if wide.0 { uncompressed = try value() }
                    if wide.1 { compressed = try value() }
                    if wide.2 { offset = try value() }
                } else if id == 0x7075 {
                    guard bodyEnd - body >= 5, data[body] == 1,
                          let path = String(validating: data[(body + 5)..<bodyEnd], as: UTF8.self)
                    else { throw ZipArchiveError("This ZIP directory contains an invalid Unicode path.") }
                    unicodePath = path
                }
                at = bodyEnd
            }
        }
    }

    /// Expands one entry into memory. The output never grows past the size the checked directory declared.
    func contents(of entry: ZipArchiveEntry) throws -> Data {
        let packed = try packedBytes(of: entry)
        let output: Data
        switch entry.method {
        case 0: output = Data(packed)
        case 8: output = try Self.inflate(packed, size: entry.sizeBytes)
        default: throw ZipArchiveError.unknownMethod
        }
        guard output.count == entry.sizeBytes, Self.crc32(output) == entry.crc else { throw ZipArchiveError.damagedEntry }
        return output
    }

    func packedBytes(of entry: ZipArchiveEntry) throws -> Data {
        guard !entry.isEncrypted else { throw ZipArchiveError("This file is password protected.") }
        let header = entry.headerOffset
        guard header >= 0, header + 30 <= data.count, Self.u32(data, header) == 0x0403_4b50 else { throw ZipArchiveError.damaged }
        let start = header + 30 + Self.u16(data, header + 26) + Self.u16(data, header + 28)
        guard start <= data.count, entry.compressedBytes <= data.count - start else { throw ZipArchiveError.damaged }
        return data[start..<(start + entry.compressedBytes)]
    }

    private static func inflate(_ packed: Data, size: Int) throws -> Data {
        // One spare byte shows a stream that is longer than it declared.
        var output = Data(count: size + 1)
        let written = output.withUnsafeMutableBytes { target in
            packed.withUnsafeBytes { source -> Int in
                guard let to = target.bindMemory(to: UInt8.self).baseAddress,
                      let from = source.bindMemory(to: UInt8.self).baseAddress else { return 0 }
                return compression_decode_buffer(to, size + 1, from, source.count, nil, COMPRESSION_ZLIB)
            }
        }
        guard written == size else { throw ZipArchiveError.damagedEntry }
        return output.prefix(size)
    }

    private static let crcTable: [UInt32] = (0..<256).map { index in
        (0..<8).reduce(UInt32(index)) { value, _ in value & 1 == 1 ? 0xedb8_8320 ^ (value >> 1) : value >> 1 }
    }

    /// `previous` is the checksum of the bytes before these.
    static func crc32(_ data: Data, after previous: UInt32 = 0) -> UInt32 {
        let table = crcTable
        return ~data.withUnsafeBytes { bytes in
            bytes.reduce(~previous) { table[Int(($0 ^ UInt32($1)) & 0xff)] ^ ($0 >> 8) }
        }
    }
}

/// Entry names: decoding, safety rules and collisions (zipArchiveSafety.ts). Works on scalars so a combining mark after
/// a slash cannot hide a path separator.
enum ZipArchivePath {
    private static let cp437: [Character] = Array(
        "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀"
            + "αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{00A0}"
    )
    private static let reserved: Set<String> = {
        let numbered = ["com", "lpt"].flatMap { base in "123456789¹²³".map { "\(base)\($0)" } }
        return Set(["con", "prn", "aux", "nul", "conin$", "conout$"] + numbered)
    }()

    static func decode(_ bytes: Data) -> String {
        String(validating: bytes, as: UTF8.self)
            ?? String(bytes.map { $0 < 128 ? Character(UnicodeScalar($0)) : cp437[Int($0) - 128] })
    }

    static func validate(_ raw: String) throws -> (segments: [String], isDirectory: Bool) {
        var scalars = Array(raw.unicodeScalars)
        guard !scalars.isEmpty else { throw ZipArchiveError("Archive contains an empty entry path.") }
        guard raw.utf16.count <= ZipArchiveLimits.pathLength else { throw ZipArchiveError("An archive path is too long to preview.") }
        guard !scalars.contains(where: isForbidden) else {
            throw ZipArchiveError("Archive contains an unsafe control or directional character.")
        }
        guard !scalars.contains("\\"), !scalars.contains(":"), scalars.first != "/" else {
            throw ZipArchiveError("Archive contains an unsafe absolute, drive or backslash path.")
        }
        let isDirectory = scalars.last == "/"
        while scalars.last == "/" { scalars.removeLast() }
        let segments = scalars.split(separator: "/", omittingEmptySubsequences: false)
        guard segments.count <= ZipArchiveLimits.depth else {
            throw ZipArchiveError("Archive directory nesting exceeds the safety limit.")
        }
        let names = try segments.map { segment -> String in
            guard !segment.isEmpty else { throw ZipArchiveError("Archive contains an empty path segment.") }
            let name = String(String.UnicodeScalarView(segment))
            let onlyDots = segment.allSatisfy { $0 == "." || $0 == " " }
            guard name != ".", !(onlyDots && name.contains("..")) else {
                throw ZipArchiveError("Archive contains a zip-slip path traversal entry.")
            }
            let stem = segment.reversed().drop { $0 == "." || $0 == " " }.reversed().prefix { $0 != "." }
            guard !reserved.contains(String(String.UnicodeScalarView(stem)).lowercased()) else {
                throw ZipArchiveError("Archive contains a reserved device name.")
            }
            return name
        }
        return (names, isDirectory)
    }

    private static func isForbidden(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0...0x1f, 0x7f...0x9f, 0x202a...0x202e, 0x2066...0x2069, 0x200e, 0x200f, 0x061c, 0xe0000...0xe007f: true
        default: false
        }
    }

    static func rejectCollisions(_ entries: [ZipArchiveEntry]) throws {
        var files: Set<String> = [], folders: Set<String> = []
        for entry in entries {
            let parts = entry.path.lowercased().unicodeScalars.split(separator: "/").map { String($0) }
            var parent = ""
            for part in parts.dropLast() {
                parent += (parent.isEmpty ? "" : "/") + part
                folders.insert(parent)
            }
            let key = parts.joined(separator: "/")
            // A folder may be listed twice; a file may not share its path with anything.
            if entry.isDirectory { folders.insert(key) } else if !files.insert(key).inserted { throw ZipArchiveError.collision }
        }
        guard files.isDisjoint(with: folders) else { throw ZipArchiveError.collision }
    }
}

// MARK: - Tree

/// Folders first, single-child folder chains joined into one row (apps/mobile/src/features/files/zipTree.ts).
struct ZipTreeNode: Identifiable, Sendable, Equatable {
    let path: String
    let label: String
    let entry: ZipArchiveEntry?
    let children: [ZipTreeNode]
    let fileCount: Int
    var id: String { (entry == nil ? "d:" : "f:") + path }

    private final class Builder {
        let path: String, name: String, entry: ZipArchiveEntry?
        var children: [String: Builder] = [:]
        init(path: String, name: String, entry: ZipArchiveEntry?) { self.path = path; self.name = name; self.entry = entry }

        func freeze() -> ZipTreeNode {
            var current = self, label = name
            while !current.path.isEmpty, current.entry == nil, current.children.count == 1,
                  let only = current.children.values.first, only.entry == nil {
                current = only
                label += "/" + only.name
            }
            let children = current.children.values
                .sorted { left, right in
                    if (left.entry == nil) != (right.entry == nil) { return left.entry == nil }
                    let order = left.name.localizedStandardCompare(right.name)
                    return order == .orderedSame ? left.name < right.name : order == .orderedAscending
                }
                .map { $0.freeze() }
            return ZipTreeNode(
                path: current.path, label: label, entry: current.entry, children: children,
                fileCount: current.entry == nil ? children.reduce(0) { $0 + $1.fileCount } : 1
            )
        }
    }

    static func build(_ entries: [ZipArchiveEntry]) -> [ZipTreeNode] {
        let root = Builder(path: "", name: "", entry: nil)
        for entry in entries {
            let parts = entry.path.unicodeScalars.split(separator: "/").map { String($0) }
            var current = root
            for (index, part) in parts.enumerated() {
                let isFile = index == parts.count - 1 && !entry.isDirectory
                let key = isFile ? part : part + "/"
                let child = current.children[key] ?? Builder(
                    path: parts[...index].joined(separator: "/"), name: part, entry: isFile ? entry : nil
                )
                current.children[key] = child
                current = child
            }
        }
        return root.freeze().children
    }

    struct Row: Identifiable, Equatable { let node: ZipTreeNode; let depth: Int; var id: String { node.id } }

    /// Visible rows. A filter checks whole paths and opens every folder that holds a match.
    static func rows(_ nodes: [ZipTreeNode], collapsed: Set<String>, query: String) -> [Row] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        func visit(_ node: ZipTreeNode, _ depth: Int) -> [Row] {
            if let entry = node.entry {
                return needle.isEmpty || entry.path.lowercased().contains(needle) ? [Row(node: node, depth: depth)] : []
            }
            let open = !needle.isEmpty || !collapsed.contains(node.path)
            let children = open ? node.children.flatMap { visit($0, depth + 1) } : []
            return needle.isEmpty || !children.isEmpty ? [Row(node: node, depth: depth)] + children : []
        }
        return nodes.flatMap { visit($0, 0) }
    }

    /// Muted parents before the folder's own name; long chains keep the first and last parent.
    static func folderLabel(_ label: String) -> (prefix: String, name: String) {
        let parts = label.components(separatedBy: "/")
        guard let name = parts.last, parts.count > 1 else { return ("", label) }
        if parts.count > 3 { return ("\(parts[0])/…/\(parts[parts.count - 2])/", name) }
        return (parts.dropLast().joined(separator: "/") + "/", name)
    }
}

// MARK: - View

/// Browses a ZIP attachment without unpacking it to disk (RN ZipArchiveView.tsx).
struct ZipArchiveView: View {
    let name: String
    let subtitle: String
    let source: AttachmentDocumentSource
    var actions = AttachmentDocumentActions()

    enum Phase {
        case loading
        case ready(ZipArchive, [ZipTreeNode])
        case failed(String)
    }

    @Environment(\.goatPalette) private var palette
    @State private var phase: Phase = .loading
    @State private var query = ""
    @State private var collapsed: Set<String> = []
    @State private var selected: ZipArchiveEntry?
    @State private var attempt = 0
    @State private var savedFile: SentAttachmentFile?
    @State private var alert: UserVisibleAlert?

    var body: some View {
        Group {
            switch phase {
            case .loading: ProgressView(AttachmentViewerL10n.pick("Opening ZIP…", "ZIP 여는 중…"))
            case .failed(let message): failure(message)
            case .ready(let archive, let tree): list(archive, tree)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(name)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar { toolbar }
        .task(id: attempt) { await open() }
        .attachmentAlert($alert)
        .attachmentShareSheet($savedFile)
        .sheet(item: $selected) { entry in entryPage(entry) }
    }

    private func open() async {
        phase = .loading
        do {
            let data = try await source.read()
            let opened = try await Task.detached(priority: .userInitiated) {
                let archive = try ZipArchive(data: data)
                return (archive, ZipTreeNode.build(archive.entries))
            }.value
            try Task.checkCancellation()
            phase = .ready(opened.0, opened.1)
        } catch {
            if !Task.isCancelled { phase = .failed(error.localizedDescription) }
        }
    }

    private func save() {
        Task { @MainActor in
            do {
                savedFile = try await source.staged(name: name)
            } catch {
                alert = UserVisibleAlert(title: AttachmentViewerL10n.pick("Could not save file", "파일을 저장할 수 없음"), message: error.localizedDescription)
            }
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .principal) { AttachmentTitleView(title: name, subtitle: title) }
        ToolbarItem(placement: .primaryAction) {
            Menu {
                Button(AttachmentViewerL10n.pick("Save ZIP", "ZIP 저장"), systemImage: "square.and.arrow.up", action: save)
                if let remove = actions.removeFromDraft {
                    Button(AttachmentViewerL10n.pick("Remove from draft", "초안에서 제거"), systemImage: "trash", role: .destructive, action: remove)
                }
            } label: {
                Image(systemName: "ellipsis.circle").foregroundStyle(palette.foreground.color)
            }
            .accessibilityLabel(AttachmentViewerL10n.pick("ZIP actions", "ZIP 작업"))
        }
    }

    private var title: String {
        guard case .ready(let archive, _) = phase else { return subtitle }
        return subtitle.isEmpty ? Self.count(archive.fileCount) : "\(Self.count(archive.fileCount)) · \(subtitle)"
    }

    static func count(_ files: Int) -> String {
        files == 1 ? AttachmentViewerL10n.pick("1 file", "파일 1개") : AttachmentViewerL10n.pick("\(files) files", "파일 \(files)개")
    }

    private func failure(_ message: String) -> some View {
        GoatErrorStateView(
            title: AttachmentViewerL10n.pick("Couldn't browse this ZIP", "ZIP을 열 수 없음"),
            message: message + " " + AttachmentViewerL10n.pick("Save the ZIP to open it in another app.", "다른 앱에서 열려면 ZIP을 저장하세요."),
            retryTitle: AttachmentViewerL10n.pick("Try again", "다시 시도"), onRetry: { attempt += 1 },
            secondaryTitle: AttachmentViewerL10n.pick("Save ZIP", "ZIP 저장"), onSecondary: save
        )
    }

    private func list(_ archive: ZipArchive, _ tree: [ZipTreeNode]) -> some View {
        let rows = ZipTreeNode.rows(tree, collapsed: collapsed, query: query)
        return VStack(spacing: 0) {
            filterField(archive.fileCount)
            if rows.isEmpty {
                if query.isEmpty {
                    GoatEmptyStateView(
                        symbolName: "archivebox", title: AttachmentViewerL10n.pick("This ZIP is empty", "빈 ZIP"),
                        subtitle: AttachmentViewerL10n.pick("It has no files.", "파일이 없습니다.")
                    )
                } else {
                    GoatEmptyStateView(
                        symbolName: "magnifyingglass", title: AttachmentViewerL10n.pick("No files match “\(query)”", "“\(query)”와 일치하는 파일 없음"),
                        subtitle: AttachmentViewerL10n.pick("The filter checks file names and folder paths.", "파일 이름과 폴더 경로에서 찾습니다."),
                        actionTitle: AttachmentViewerL10n.pick("Clear filter", "필터 지우기"), onAction: { query = "" }
                    )
                }
            } else {
                ScrollView {
                    LazyVStack(spacing: 0) { ForEach(rows) { row($0) } }.padding(.bottom, 8)
                }
                #if os(iOS)
                .scrollDismissesKeyboard(.immediately)
                #endif
            }
        }
    }

    private func filterField(_ files: Int) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            TextField(AttachmentViewerL10n.pick("Filter \(Self.count(files))", "\(Self.count(files))에서 찾기"), text: $query)
                .textFieldStyle(.plain)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
                .accessibilityLabel(AttachmentViewerL10n.pick("Filter files in ZIP", "ZIP 파일 찾기"))
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(palette.iconMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(AttachmentViewerL10n.pick("Clear filter", "필터 지우기"))
            }
        }
        .padding(.leading, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
    }

    private func row(_ row: ZipTreeNode.Row) -> some View {
        let node = row.node, isFolder = node.entry == nil
        let isOpen = !query.isEmpty || !collapsed.contains(node.path)
        let label = isFolder ? ZipTreeNode.folderLabel(node.label) : ("", node.label)
        let detail = node.entry.map { AttachmentViewerL10n.size($0.sizeBytes) } ?? (isOpen ? "" : Self.count(node.fileCount))
        return Button {
            if let entry = node.entry { selected = entry } else if collapsed.remove(node.path) == nil { collapsed.insert(node.path) }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                    .font(.system(size: 12, weight: .medium)).foregroundStyle(palette.iconMuted.color)
                    .frame(width: 14).opacity(isFolder ? 1 : 0)
                GoatFileEntryGlyph(path: node.path, kind: isFolder ? .directory : .file, size: 17, renderingMode: .brand)
                (Text(label.0).foregroundStyle(palette.foregroundMuted.color) + Text(label.1).foregroundStyle(palette.foreground.color))
                    .font(.system(size: 15)).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 8)
                Text(detail).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color).monospacedDigit()
            }
            .padding(.leading, 12 + CGFloat(min(row.depth, 8)) * 18)
            .padding(.trailing, GoatTokens.Layout.screenHorizontalPadding)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(isFolder ? AttachmentViewerL10n.pick("\(node.path) folder", "\(node.path) 폴더") : node.path)
        .accessibilityValue(isFolder ? (isOpen ? AttachmentViewerL10n.pick("Expanded", "펼침") : AttachmentViewerL10n.pick("Collapsed", "접힘")) : detail)
    }

    private func entryPage(_ entry: ZipArchiveEntry) -> some View {
        let folder = ([name] + entry.path.components(separatedBy: "/").dropLast()).joined(separator: " / ")
        return NavigationStack {
            if case .ready(let archive, _) = phase {
                AttachmentDocumentViewer(
                    name: entry.name, mimeType: entry.mimeType,
                    subtitle: "\(folder) · \(AttachmentViewerL10n.size(entry.sizeBytes))",
                    source: .zipEntry(archive, entry), sizeBytes: entry.sizeBytes,
                    previewByteLimit: ZipArchiveLimits.entryPreviewBytes,
                    actions: AttachmentDocumentActions(addToChat: actions.addToChat)
                )
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.string(.actionDone)) { selected = nil } }
                }
            }
        }
    }
}
