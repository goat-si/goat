import Foundation

@main
enum FeedTestRunner {
  static func main() {
    FeedReducerRegistry.shared.register(TestFeedReducerBackend.make)
    testRowBatches()
    testPolicies()
    testMarkdown()
    print("thread feed core: \(checks - failures)/\(checks) checks passed")
    exit(failures == 0 ? 0 : 1)
  }
}
