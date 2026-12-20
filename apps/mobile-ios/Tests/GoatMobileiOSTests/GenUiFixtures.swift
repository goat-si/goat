import Foundation

/// The two all-features cards RN and the Rust contract test against: `buildFullCard()` in
/// `packages/goat2-client/src/genui/genui.test.ts` and `sample_all_features_card()` in `crates/goat2-contracts/src/genui/tests.rs`.
enum GenUiFixtures {
    static let clientFullCard = #"""
{"version":1,"cardId":"release-gate","title":"Release Gate","subtitle":"Declarative zero-egress card","dismissible":true,
"initialState":{"env":"staging","retries":2,"approved":true,"notes":"Ready for canary","activeTab":"controls"},
"bindings":[{"kind":"value","nodeId":"inp-notes","stateKey":"notes","defaultValue":""},
{"kind":"visibility","nodeId":"cal-note","stateKey":"approved","op":"truthy"},
{"kind":"disabled","nodeId":"btn-send","stateKey":"approved","op":"falsy"},
{"kind":"text_template","nodeId":"txt-summary","template":"Env {{env}} (retries={{retries}}, total={{total}})"},
{"kind":"computed","targetKey":"total","op":"sum","sourceKeys":["retries"]}],
"intents":{"send":{"kind":"send_prompt","promptTemplate":"Deploy to {{env}} with {{retries}} retries: {{notes}}"},
"submit":{"kind":"submit_form","title":"Release approval","fields":["env","approved","retries"]},
"setProd":{"kind":"set_state","stateKey":"env","value":"production"},
"reset":{"kind":"reset_state"},
"copy":{"kind":"copy_text","textTemplate":"ENV={{env}} RETRIES={{retries}}"},
"open":{"kind":"open_file","relativePath":"crates/goat2-contracts/src/genui.rs","line":12},
"propose":{"kind":"run_command_proposal","commandTemplate":"pnpm --filter @goat2/client test","rationale":"Run unit tests"},
"dismiss":{"kind":"dismiss"}},
"root":{"type":"stack","id":"root","direction":"vertical","gap":"default","children":[
{"type":"heading","id":"h-1","text":"Checks","level":2},
{"type":"text","id":"txt-summary","text":"Placeholder","style":"body","tone":"neutral"},
{"type":"badge","id":"b-1","label":"Zero egress","tone":"info"},
{"type":"grid","id":"g-1","columns":2,"gap":"compact","children":[
{"type":"metric","id":"m-1","label":"Nodes","value":"22","delta":"+22","unit":"types"},
{"type":"progress","id":"p-1","value":80,"max":100,"label":"Readiness"}]},
{"type":"divider","id":"d-1","label":"Details"},
{"type":"spacer","id":"s-1","size":"compact"},
{"type":"section","id":"sec-1","title":"Inspection","collapsible":true,"defaultCollapsed":false,"children":[
{"type":"key_value","id":"kv-1","items":[{"key":"Protocol","value":"v1","mono":true}]},
{"type":"table","id":"t-1","caption":"Gate results","columns":[{"key":"gate","label":"Gate","align":"start"},{"key":"ms","label":"ms","align":"end","numeric":true}],"rows":[["contracts","42"]]},
{"type":"code","id":"c-1","language":"bash","code":"cargo test -p goat2-contracts","copyable":true},
{"type":"callout","id":"cal-note","title":"CSP Safe","body":"No iframe or remote requests.","tone":"neutral"},
{"type":"list","id":"l-1","style":"checklist","items":[{"text":"Bindings verified","checked":true}]}]},
{"type":"tabs","id":"tabs-1","stateKey":"activeTab","tabs":[{"id":"controls","label":"Controls","children":[
{"type":"text_input","id":"inp-notes","label":"Notes","stateKey":"notes","placeholder":"Add notes","submitIntentId":"send"},
{"type":"select","id":"sel-env","label":"Environment","stateKey":"env","options":[{"value":"staging","label":"Staging"},{"value":"production","label":"Production"}]},
{"type":"toggle","id":"tog-app","label":"Approved","stateKey":"approved","description":"Allow dispatch"},
{"type":"slider","id":"sld-ret","label":"Retries","stateKey":"retries","min":0,"max":5,"step":1,"unit":"x"},
{"type":"radio_group","id":"rad-env","label":"Track","stateKey":"env","options":[{"value":"staging","label":"Staging","description":"Default"}]},
{"type":"button","id":"btn-send","label":"Send","intentId":"send","variant":"primary"}]}]}]}}
"""#

    static let contractFullCard = #"""
{"version":1,"cardId":"card-full-22","title":"Release Readiness","subtitle":"Interactive declarative card","dismissible":true,
"initialState":{"query":"release","enabled":true,"count":3,"env":"staging","tab":"overview"},
"bindings":[{"kind":"value","nodeId":"input-query","stateKey":"query","defaultValue":""},
{"kind":"visibility","nodeId":"callout-warn","stateKey":"enabled","op":"truthy"},
{"kind":"disabled","nodeId":"btn-send","stateKey":"enabled","op":"falsy"},
{"kind":"text_template","nodeId":"text-summary","template":"Target: {{env}} ({{count}})"},
{"kind":"computed","targetKey":"total_items","op":"count","sourceKeys":["query","env"]}],
"intents":{"send":{"kind":"send_prompt","promptTemplate":"Run check for {{env}}"},
"submit":{"kind":"submit_form","title":"Deploy config","fields":["env","enabled"]},
"toggle_env":{"kind":"set_state","stateKey":"env","value":"prod"},
"reset":{"kind":"reset_state"},
"copy":{"kind":"copy_text","textTemplate":"env={{env}}"},
"open":{"kind":"open_file","relativePath":"crates/goat2-contracts/src/genui.rs","line":1},
"propose_cmd":{"kind":"run_command_proposal","commandTemplate":"cargo test -p goat2-contracts","rationale":"Verify contract tests"},
"dismiss":{"kind":"dismiss"}},
"root":{"type":"stack","id":"root","direction":"vertical","gap":"default","align":"stretch","justify":"start","wrap":false,"children":[
{"type":"heading","id":"h1","text":"Summary","level":2},
{"type":"text","id":"text-summary","text":"Target","style":"body","tone":"neutral"},
{"type":"badge","id":"badge-1","label":"Ready","tone":"info"},
{"type":"grid","id":"grid-1","columns":2,"gap":"compact","children":[
{"type":"metric","id":"metric-1","label":"Suites","value":"22","delta":"+4","unit":"pass"},
{"type":"progress","id":"prog-1","value":75,"max":100,"label":"Coverage"}]},
{"type":"divider","id":"div-1","label":"Details"},
{"type":"spacer","id":"sp-1","size":"compact"},
{"type":"section","id":"sec-1","title":"Metadata","collapsible":true,"defaultCollapsed":false,"children":[
{"type":"key_value","id":"kv-1","items":[{"key":"Crate","value":"goat2-contracts","mono":true}]},
{"type":"table","id":"tbl-1","columns":[{"key":"name","label":"Check","align":"start","numeric":false},{"key":"ms","label":"Time","align":"end","numeric":true}],"rows":[["contracts","120"]],"caption":"Gate timing"},
{"type":"code","id":"code-1","code":"cargo test -p goat2-contracts","language":"bash","copyable":true},
{"type":"callout","id":"callout-warn","title":"Zero egress","body":"Rendered natively without iframes or network calls.","tone":"neutral"},
{"type":"list","id":"list-1","style":"checklist","items":[{"text":"All 22 nodes validated","checked":true}]}]},
{"type":"tabs","id":"tabs-1","stateKey":"tab","tabs":[{"id":"overview","label":"Controls","children":[
{"type":"text_input","id":"input-query","label":"Notes","stateKey":"query","placeholder":"Enter notes","multiline":false,"submitIntentId":"send"},
{"type":"select","id":"sel-env","label":"Environment","stateKey":"env","options":[{"value":"staging","label":"Staging"},{"value":"prod","label":"Production"}]},
{"type":"toggle","id":"tog-1","label":"Enable checks","stateKey":"enabled","description":"Require green gates"},
{"type":"slider","id":"sld-1","label":"Retries","stateKey":"count","min":0,"max":10,"step":1,"unit":"x"},
{"type":"radio_group","id":"rad-1","label":"Mode","stateKey":"env","options":[{"value":"staging","label":"Staging","description":"Safe default"}]},
{"type":"button","id":"btn-send","label":"Run Check","intentId":"send","variant":"primary","disabled":false}]}]}]}}
"""#

    /// The card with one change, re-encoded as JSON text.
    static func changed(_ base: String, _ change: (inout [String: Any]) -> Void) -> String {
        var object = (try? JSONSerialization.jsonObject(with: Data(base.utf8)) as? [String: Any]) ?? [:]
        change(&object)
        let data = (try? JSONSerialization.data(withJSONObject: object)) ?? Data()
        return String(decoding: data, as: UTF8.self)
    }
}
