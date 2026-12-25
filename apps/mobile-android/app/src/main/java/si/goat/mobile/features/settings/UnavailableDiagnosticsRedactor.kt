package si.goat.mobile.features.settings

internal object UnavailableDiagnosticsRedactor : RustDiagnosticsRedactorBinding {
    override fun redactDiagnosticsText(text: String): String = RustWave2SettingsAdapter.REDACTION_MARKER
    override fun redactDiagnosticsJson(rawJson: String): String = RustWave2SettingsAdapter.REDACTION_MARKER
}
