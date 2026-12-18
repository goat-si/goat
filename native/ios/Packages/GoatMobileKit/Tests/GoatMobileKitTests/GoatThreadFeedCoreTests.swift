import Testing
@testable import GoatThreadFeedCore

@Suite("GoatThreadFeedCore")
struct GoatThreadFeedCoreTests {
  @Test("WebViewLru enforces 2/1/0 pressure caps cleanly")
  func webViewLruCaps() {
    var lru = WebViewLru()
    #expect(lru.touch("r1").granted == true)
    #expect(lru.touch("r2").granted == true)
    let third = lru.touch("r3")
    #expect(third.granted == true)
    #expect(third.evicted == ["r1"])
    #expect(lru.live == ["r3", "r2"])

    let warnEvicted = lru.setPressure(.memoryWarning)
    #expect(warnEvicted == ["r2"])
    #expect(lru.live == ["r3"])

    let bgEvicted = lru.setPressure(.background)
    #expect(bgEvicted == ["r3"])
    #expect(lru.live.isEmpty)
    #expect(lru.touch("r4").granted == false)
  }

  @Test("FeedMarkdown parses inline and display math plus fenced code blocks")
  func markdownParsesMathAndCode() {
    let blocks = FeedMarkdown.parse("Inline $x^2$ formula\n\n$$\\frac{a}{b}$$\n\n```swift\nlet n = 1\n```")
    let hasMathRun = blocks.contains { block in
      if case let .paragraph(runs) = block {
        return runs.contains { $0.kind == .math }
      }
      return false
    }
    let hasCodeBlock = blocks.contains { block in
      if case .code = block { return true }
      return false
    }
    #expect(hasMathRun)
    #expect(hasCodeBlock)
  }

  @Test("FeedMarkdown skips sigils, double-emphasis dollars, and www URLs")
  func markdownSkipsSigilsAndUrls() {
    let sigilRuns = FeedMarkdown.inline("Run $cxc-loop$ and $FOO_BAR$ with www.example.com/a_b_c")
    #expect(sigilRuns.allSatisfy { $0.kind != .math })
    #expect(sigilRuns.allSatisfy { !$0.italic })

    let dollarBold = FeedMarkdown.inline("Price $**10**$ ok")
    #expect(dollarBold.allSatisfy { $0.kind == .text && !$0.bold })
  }
}
