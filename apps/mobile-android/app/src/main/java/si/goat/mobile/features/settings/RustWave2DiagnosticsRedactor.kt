package si.goat.mobile.features.settings

/** 1:1 mirror of `wire_redact_diagnostics_text` and `wire_redact_diagnostics_json`. */
interface RustDiagnosticsRedactorBinding {
    fun redactDiagnosticsText(text: String): String
    fun redactDiagnosticsJson(rawJson: String): String
}
