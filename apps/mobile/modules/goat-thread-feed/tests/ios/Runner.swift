import Foundation

@main
enum FeedTestRunner {
  static func main() {
    testRowBatches()
    testPolicies()
    testMarkdown()
    runViewTests()
    print("goat-thread-feed: \(checks - failures)/\(checks) checks passed")
    exit(failures == 0 ? 0 : 1)
  }
}
