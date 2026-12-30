import SwiftUI
import os
import XCTest
@testable import GoatMobileiOSCore

/// An answer with prose, lists, code and a table, in three lengths.
enum Build32Reply {
    static func text(_ turn: Int) -> String {
        var text = "", part = 0
        let length = turn.isMultiple(of: 7) ? 6_000 : turn.isMultiple(of: 3) ? 2_400 : 500
        while text.utf16.count < length {
            part += 1
            text += """
            ## \(part)번째 정리, turn \(turn)

            스크롤을 조금만 올려도 화면이 크게 움직이지 않아야 합니다. The quick brown fox jumps over the lazy dog. **굵은 글씨**와 `code`가 함께 나옵니다.

            - 첫 번째 항목
            - 두 번째 항목은 한 줄보다 길어서 다음 줄로 넘어가는 문장입니다. More words than fit into one line.

            ```swift
            let part = \(part * turn)
            ```


            """
        }
        if turn.isMultiple(of: 2) {
            let lines = (1...30).map { "    func step\($0)(_ value: Int) -> String { return \"part \(turn) \\(value + \($0))\" } // 단계 \($0)" }
            text += "\n\n```swift\nstruct Part\(turn) {\n" + lines.joined(separator: "\n") + "\n}\n```\n"
        }
        if turn.isMultiple(of: 5) {
            text += "\n\n| Name | Value | Note |\n|---|---|---|\n"
                + (1...8).map { "| part \(turn).\($0) | **\($0 * turn)** | 메모 `n\($0)` |" }.joined(separator: "\n") + "\n"
        }
        return text
    }
}
