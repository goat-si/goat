import Foundation

/// Finds `Date <=` and `Date >=` in Swift source. The iOS 27.2 SDK declares them as back-deployed operators that some 27.2
/// betas do not export, so a call jumps to address 0. CI runs on a system that has them and cannot see the crash.
/// `a <= b` is written `!(b < a)` and `a >= b` is written `!(a < b)`.
///
/// It reads names, not types: an operand counts as a date when its last name is `now`, `date` or `deadline`, or ends in
/// `At`, `Date`, `Deadline` or `Until`. A symbol check of the built objects is the full proof.
enum DateComparisonScan {
    struct Violation: Equatable, CustomStringConvertible {
        let file: String
        let line: Int
        let text: String
        var description: String { "\(file):\(line): \(text)" }
    }

    static func violations(in source: String, file: String = "") -> [Violation] {
        source.components(separatedBy: .newlines).enumerated().compactMap { index, line in
            comparesDates(code(line)) ? Violation(file: file, line: index + 1, text: line.trimmingCharacters(in: .whitespaces)) : nil
        }
    }

    /// Scans files, and folders with everything below them, relative to `root`.
    static func violations(under root: URL, paths: [String]) throws -> (violations: [Violation], scannedFiles: Int) {
        var found: [Violation] = []
        var scanned = 0
        for path in paths {
            let url = root.appendingPathComponent(path)
            var isFolder: ObjCBool = false
            guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isFolder) else { throw CocoaError(.fileNoSuchFile) }
            let files = isFolder.boolValue
                ? (FileManager.default.enumerator(at: url, includingPropertiesForKeys: nil)?.compactMap { $0 as? URL } ?? [])
                : [url]
            for file in files where file.pathExtension == "swift" {
                scanned += 1
                found += violations(in: try String(contentsOf: file, encoding: .utf8), file: file.lastPathComponent)
            }
        }
        return (found, scanned)
    }

    /// The line without string contents and comments.
    private static func code(_ line: String) -> String {
        let withoutStrings = line.replacingOccurrences(of: #""(\\.|[^"\\])*""#, with: "\"\"", options: .regularExpression)
        return withoutStrings.components(separatedBy: "//")[0]
    }

    private static func comparesDates(_ code: String) -> Bool {
        let tokens = code.split(whereSeparator: \.isWhitespace).map(String.init)
        return tokens.indices.contains { index in
            guard tokens[index] == "<=" || tokens[index] == ">=", index > 0, index + 1 < tokens.count else { return false }
            // "elapsed(since: updatedAt) >= 5" compares the call's result, and the date is only its argument.
            let left = tokens[index - 1]
            let endsCall = left.filter { $0 == ")" }.count > left.filter { $0 == "(" }.count
            return (!endsCall && isDate(left)) || isDate(tokens[index + 1])
        }
    }

    private static func isDate(_ token: String) -> Bool {
        if token.contains("Date()") || token.contains(".distantPast") || token.contains(".distantFuture") { return true }
        let path = token.trimmingCharacters(in: CharacterSet(charactersIn: "!?(){}[],:;"))
        guard let name = path.split(whereSeparator: { ".?!(".contains($0) }).last.map(String.init) else { return false }
        return ["now", "date", "deadline"].contains(name) || ["At", "Date", "Deadline", "Until"].contains { name.hasSuffix($0) }
    }
}
