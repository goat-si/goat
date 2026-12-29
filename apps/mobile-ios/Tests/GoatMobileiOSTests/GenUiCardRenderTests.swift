import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class GenUiCardRenderTests: XCTestCase {
    static let displayCard = #"""
    {"version":1,"cardId":"display","title":"Release check","subtitle":"Build 482","dismissible":true,"root":{"type":"stack","id":"root","children":[
     {"type":"heading","id":"h","text":"Summary","level":2},
     {"type":"text","id":"t","text":"All gates passed on the release branch."},
     {"type":"text","id":"t2","text":"Updated 2 minutes ago","style":"caption"},
     {"type":"stack","id":"badges","direction":"horizontal","wrap":true,"gap":"compact","children":[
      {"type":"badge","id":"b1","label":"Ready"},{"type":"badge","id":"b2","label":"1 warning","tone":"danger"}]},
     {"type":"grid","id":"g","columns":2,"children":[
      {"type":"metric","id":"m1","label":"Tests","value":"2,543","delta":"+12"},{"type":"metric","id":"m2","label":"Size","value":"48.2","unit":"MB"}]},
     {"type":"progress","id":"p","value":72,"label":"Rollout"},
     {"type":"key_value","id":"kv","items":[{"key":"Branch","value":"release/7.2","mono":true},{"key":"Owner","value":"Mobile"}]},
     {"type":"callout","id":"c","title":"Heads up","body":"One flaky test was retried.","tone":"danger"},
     {"type":"list","id":"l","style":"checklist","items":[{"text":"Build","checked":true},{"text":"Sign"}]},
     {"type":"divider","id":"d","label":"Details"},
     {"type":"table","id":"tb","columns":[{"key":"n","label":"Suite"},{"key":"c","label":"Count","align":"end","numeric":true}],
      "rows":[["Feed","412"],["GenUI","96"]],"caption":"Per suite"},
     {"type":"code","id":"code","code":"swift test -j 4","language":"sh"}]}}
    """#

    static let inputCard = #"""
    {"version":1,"cardId":"inputs","title":"Deploy settings","initialState":{"env":"staging","notify":true,"replicas":3,"note":"","region":"eu"},
     "intents":{"apply":{"kind":"set_state","stateKey":"notify","value":false},"reset":{"kind":"reset_state"},
      "copy":{"kind":"copy_text","textTemplate":"{{env}}"},"send":{"kind":"send_prompt","promptTemplate":"Deploy {{env}}"},
      "open":{"kind":"open_file","relativePath":"docs/deploy.md"}},
     "root":{"type":"stack","id":"root","children":[
      {"type":"tabs","id":"tabs","tabs":[{"id":"basic","label":"Basic","children":[
        {"type":"select","id":"sel","label":"Environment","stateKey":"env","options":[{"value":"staging","label":"Staging"},{"value":"prod","label":"Production","description":"Needs approval"}]},
        {"type":"radio_group","id":"r","label":"Region","stateKey":"region","options":[{"value":"eu","label":"Europe"},{"value":"us","label":"United States"}]}]},
       {"id":"adv","label":"Advanced","children":[{"type":"spacer","id":"sp"},{"type":"text","id":"advt","text":"Nothing here yet."}]}]},
      {"type":"toggle","id":"tg","label":"Notify the channel","stateKey":"notify","description":"Posts when the rollout ends"},
      {"type":"slider","id":"sl","label":"Replicas","stateKey":"replicas","min":1,"max":10,"step":1},
      {"type":"text_input","id":"ti","label":"Note","stateKey":"note","placeholder":"Optional"},
      {"type":"section","id":"sec","title":"Actions","collapsible":true,"children":[
       {"type":"stack","id":"btns","direction":"horizontal","wrap":true,"gap":"compact","children":[
        {"type":"button","id":"b1","label":"Apply","intentId":"apply","variant":"primary"},
        {"type":"button","id":"b2","label":"Reset","intentId":"reset","variant":"ghost"},
        {"type":"button","id":"b3","label":"Copy env","intentId":"copy"},
        {"type":"button","id":"b4","label":"Send","intentId":"send"},
        {"type":"button","id":"b5","label":"Open doc","intentId":"open","variant":"danger"}]}]}]}}
    """#

    func testTheFixturesAreValidCards() {
        for card in [Self.displayCard, Self.inputCard] {
            if case .failure(let failure) = GenUiValidator.parse(card) { XCTFail("\(failure)") }
        }
    }
}
