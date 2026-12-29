import Compression
import Foundation

extension ZipArchive {
    /// Expands one entry into a file, a piece at a time. An entry can be many times larger than the archive, too large for memory. The file
    /// goes away again when the entry is not what the directory says.
    func write(_ entry: ZipArchiveEntry, to url: URL) throws {
        let packed = try packedBytes(of: entry)
        guard FileManager.default.createFile(atPath: url.path, contents: nil) else { throw CocoaError(.fileWriteUnknown) }
        do {
            let file = try FileHandle(forWritingTo: url)
            defer { try? file.close() }
            var written = 0, checksum: UInt32 = 0
            func take(_ piece: Data) throws {
                written += piece.count
                guard written <= entry.sizeBytes else { throw ZipArchiveError.damagedEntry }
                checksum = Self.crc32(piece, after: checksum)
                try file.write(contentsOf: piece)
            }
            switch entry.method {
            case 0: try Self.forEachPiece(of: packed, take)
            case 8: try Self.forEachInflatedPiece(of: packed, take)
            default: throw ZipArchiveError.unknownMethod
            }
            guard written == entry.sizeBytes, checksum == entry.crc else { throw ZipArchiveError.damagedEntry }
        } catch {
            try? FileManager.default.removeItem(at: url)
            throw error
        }
    }

    private static let pieceBytes = 64 * 1024

    private static func forEachPiece(of data: Data, _ take: (Data) throws -> Void) throws {
        var rest = data[...]
        while !rest.isEmpty {
            try take(rest.prefix(pieceBytes))
            rest = rest.dropFirst(pieceBytes)
        }
    }

    private static func forEachInflatedPiece(of packed: Data, _ take: (Data) throws -> Void) throws {
        var rest = packed[...]
        let filter = try InputFilter(.decompress, using: .zlib, bufferCapacity: pieceBytes) { (count: Int) -> Data? in
            defer { rest = rest.dropFirst(count) }
            return rest.isEmpty ? nil : Data(rest.prefix(count))
        }
        func next() throws -> Data? {
            do { return try filter.readData(ofLength: pieceBytes) } catch is FilterError { throw ZipArchiveError.damagedEntry }
        }
        var isDone = false
        while !isDone {
            try autoreleasepool {
                guard let piece = try next(), !piece.isEmpty else { return isDone = true }
                try take(piece)
            }
        }
    }
}
