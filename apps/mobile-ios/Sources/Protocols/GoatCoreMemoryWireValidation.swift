import Foundation

// packages/contracts/src/memory.ts:59-62 and baseSchemas.ts:300-309.
enum GoatCoreMemoryWireValidation {
    static func isMemoryID(_ value: String) -> Bool {
        value.range(of: "^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$", options: .regularExpression) != nil
    }
    static func isEnvironmentID(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}
