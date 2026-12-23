import Foundation

/// Finds `Date <=` and `Date >=` in Swift source. The iOS 27.2 SDK declares them as back-deployed operators that some 27.2
/// betas do not export, so a call jumps to address 0. CI runs on a system that has them and cannot see the crash.
/// `a <= b` is written `!(b < a)` and `a >= b` is written `!(a < b)`.
///
/// It reads names, not types: an operand counts as a date when its last name is `now`, `date` or `deadline`, or ends in
/// `At`, `Date`, `Deadline` or `Until`. A number on either side (a literal or a name ending in `Ms`) rules a date out. A symbol check of
/// the built objects is the full proof: `nm -u` must not list `$s10Foundation4DateV2leoi` or `$s10Foundation4DateV2geoi`.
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
            let left = operand(tokens[index - 1])
            let endsCall = left.filter { $0 == ")" }.count > left.filter { $0 == "(" }.count
            let right = tokens[index + 1]
            if isNumber(left) || isNumber(right) { return false }
            return (!endsCall && isDate(left)) || isDate(right)
        }
    }

    /// The comparison in "precondition(startedAt <= limit)" starts after the bracket that is still open.
    private static func operand(_ token: String) -> String {
        var closed = 0
        for index in token.indices.reversed() {
            if token[index] == ")" { closed += 1 }
            guard token[index] == "(" else { continue }
            if closed == 0 { return String(token[token.index(after: index)...]) }
            closed -= 1
        }
        return token
    }

    /// The last name of an operand. A call counts by its own name, since its arguments say nothing about the result.
    private static func name(of path: String) -> String? {
        let callee = path.prefix { $0 != "(" }
        return callee.split(whereSeparator: { ".?!".contains($0) }).last.map(String.init)
    }

    private static func isNumber(_ token: String) -> Bool {
        let path = token.trimmingCharacters(in: CharacterSet(charactersIn: "!?(){}[],:;-"))
        return path.first?.isNumber == true || name(of: path)?.hasSuffix("Ms") == true
    }

    private static func isDate(_ token: String) -> Bool {
        // An interval between two dates is a number.
        if token.contains(".timeIntervalSince") { return false }
        if token.contains("Date()") || token.contains(".distantPast") || token.contains(".distantFuture") { return true }
        let path = token.trimmingCharacters(in: CharacterSet(charactersIn: "!?(){}[],:;"))
        guard let name = name(of: path) else { return false }
        return ["now", "date", "deadline"].contains(name) || ["At", "Date", "Deadline", "Until"].contains { name.hasSuffix($0) }
    }
}
