import Foundation
import Synchronization

/// ICU's own \w, asked once per scalar and cached. Deriving it from Swift's Unicode properties disagreed with ICU on 39
/// scalars (the system ICU's data is not Swift's), so a scanner that must match an ICU pattern asks ICU itself.
enum IcuWordClass {
    private static let cache = Mutex<[UInt32: Bool]>([:])

    static func isWord(_ scalar: Unicode.Scalar) -> Bool {
        if scalar.isASCII {
            return ("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar) || ("0"..."9").contains(scalar) || scalar == "_"
        }
        if let known = cache.withLock({ $0[scalar.value] }) { return known }
        let text = String(Character(scalar))
        let regex = try? NSRegularExpression(pattern: #"\A\w\z"#)
        let isWord = regex?.firstMatch(in: text, range: NSRange(location: 0, length: (text as NSString).length)) != nil
        cache.withLock { $0[scalar.value] = isWord }
        return isWord
    }
}

