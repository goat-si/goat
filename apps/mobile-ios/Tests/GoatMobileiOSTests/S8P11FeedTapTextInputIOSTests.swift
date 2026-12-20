import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Gate relay Job 13 (i), GOAT Dev iPhone at c80398da0a: tapping the "Find in thread" field over the feed brought no
/// keyboard. The feed tap recognizer (P11T-04) watches the whole feed area, the find bar floats over it, so the tap that
/// focused the field also asked to close the keyboard. A tap on a text input must never be the feed tap.
@MainActor
final class S8P11FeedTapTextInputIOSTests: XCTestCase {
    func testATapOnATextInputOverTheFeedIsNotAFeedTap() throws {
        #if canImport(UIKit)
        let bar = UINavigationBar()
        let action = UIButton()
        bar.addSubview(action)
        XCTAssertTrue(ThreadFeedTapRecognizer.ignoresTouch(on: action), "a navigation action never belongs to the feed")
        let field = UITextField()
        XCTAssertTrue(ThreadFeedTapRecognizer.ignoresTouch(on: field), "a text field (the find bar's)")
        let search = UISearchTextField()
        XCTAssertTrue(ThreadFeedTapRecognizer.ignoresTouch(on: search))
        let editor = UITextView()
        editor.isEditable = true
        XCTAssertTrue(ThreadFeedTapRecognizer.ignoresTouch(on: editor), "an editable text view")
        let inner = UIView()
        field.addSubview(inner)
        XCTAssertTrue(ThreadFeedTapRecognizer.ignoresTouch(on: inner), "a view inside a text field")

        let paragraph = UITextView()
        paragraph.isEditable = false
        paragraph.isSelectable = true
        XCTAssertFalse(ThreadFeedTapRecognizer.ignoresTouch(on: paragraph), "selectable feed text still closes the keyboard")
        XCTAssertFalse(ThreadFeedTapRecognizer.ignoresTouch(on: UIView()), "empty feed space still closes the keyboard")
        #else
        throw XCTSkip("iOS only: UIKit touch routing")
        #endif
    }
}
