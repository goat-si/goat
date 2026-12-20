import Foundation

// packages/contracts/src/memory.ts:59-62 and baseSchemas.ts:300-309.
enum GoatCoreMemoryWireValidation {
    static func isMemoryID(_ value: String) -> Bool {
        value.range(of: "^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$", options: .regularExpression) != nil
    }
    static func isEnvironmentID(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    static func isCanonical(_ value: String) -> Bool {
        !value.isEmpty && value == value.trimmingCharacters(in: .whitespacesAndNewlines) && value.unicodeScalars.count <= 1024
    }
    static func isKey(_ value: String) -> Bool { isCanonical(value) && value.utf8.count <= 512 }
    static func isDigest(_ value: String) -> Bool {
        value.utf8.count == 64 && value.unicodeScalars.allSatisfy { (48...57).contains(Int($0.value)) || (97...102).contains(Int($0.value)) }
    }
    private struct AnyKey: CodingKey {
        let stringValue: String
        let intValue: Int? = nil
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
    }
    static func rejectUnknown(_ decoder: any Decoder, allowed: Set<String>) throws {
        let raw = try decoder.container(keyedBy: AnyKey.self)
        guard raw.allKeys.allSatisfy({ allowed.contains($0.stringValue) }) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown Memory field"))
        }
    }

}
