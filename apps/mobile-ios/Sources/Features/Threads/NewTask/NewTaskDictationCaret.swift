import Foundation

/// The editor counts its caret in UTF-16 units and dictation in characters, so an emoji before the caret is several units in
/// one and a single step in the other.
enum NewTaskDictationCaret {
    static func snapshot(owner: String, text: String, cursorUTF16: Int) -> VoiceDraftSnapshot {
        .fromUTF16Selection(ownerKey: owner, text: text, utf16Start: cursorUTF16, utf16End: cursorUTF16, revision: 0)
    }

    static func utf16Offset(in text: String, afterCharacters count: Int) -> Int { text.prefix(max(0, count)).utf16.count }
}
