val composeStabilityConfigFile = layout.buildDirectory.file("generated/compose/stability-config.conf")
val composeStabilityConfigText = """
    |// Immutable JDK & Android types passed through Compose state models.
    |java.time.Instant
    |java.time.LocalDate
    |java.time.LocalTime
    |java.time.LocalDateTime
    |java.time.OffsetDateTime
    |java.time.ZonedDateTime
    |java.time.ZoneId
    |java.time.Duration
    |java.util.UUID
    |android.net.Uri
    |
""".trimMargin()

val generateComposeStabilityConfig = tasks.register("generateComposeStabilityConfig") {
    group = "build"
    description = "Generates Compose compiler stability configuration for immutable JDK and Android value types."
    inputs.property("stabilityConfig", composeStabilityConfigText)
    outputs.file(composeStabilityConfigFile)
    doLast {
        val out = composeStabilityConfigFile.get().asFile
        out.parentFile.mkdirs()
        out.writeText(composeStabilityConfigText)
    }
}

