import Foundation

enum NewTaskDictationCaret {
    static func snapshot(owner: String, text: String, cursorUTF16: Int) -> VoiceDraftSnapshot {
        VoiceDraftSnapshot(ownerKey: owner, text: text, selectionStart: cursorUTF16, selectionEnd: cursorUTF16, revision: 0)
    }

    static func utf16Offset(in text: String, afterCharacters count: Int) -> Int { count }
}
