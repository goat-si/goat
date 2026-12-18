import Testing
@testable import GoatHighlightsCore

@Suite("GoatHighlightsCore")
struct GoatHighlightsCoreTests {
  @Test("Tokenizes source through CGoatHighlights wasm2c engine")
  func tokenizesBasicSource() {
    let records = GoatHighlightsTokenizer.shared.tokenize("const answer = 42;\n", language: 1)
    #expect(records != nil)
    #expect((records?.count ?? 0) >= 2)
    #expect((records?.count ?? 1) % 2 == 0)
    // Line terminator sentinel is UINT32_MAX in the tokenId slot.
    #expect(records?.contains(UInt32.max) == true)
  }

  @Test("Rejects out-of-range language IDs cleanly")
  func rejectsInvalidLanguageIds() {
    #expect(GoatHighlightsTokenizer.shared.tokenize("let x = 1", language: -1) == nil)
    #expect(GoatHighlightsTokenizer.shared.tokenize("let x = 1", language: 256) == nil)
  }

  @Test("trimMemory resets lexer instance and lazily re-instantiates identically")
  func trimMemoryAndReinstantiates() {
    let source = "const answer = 42;\n"
    let before = GoatHighlightsTokenizer.shared.tokenize(source, language: 1)
    #expect(before != nil)
    GoatHighlightsTokenizer.shared.trimMemory()
    GoatHighlightsTokenizer.shared.trimMemory()
    let after = GoatHighlightsTokenizer.shared.tokenize(source, language: 1)
    #expect(after == before)
  }
}
