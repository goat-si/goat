package si.goat.mobile.core

import si.goat.mobile.BuildConfig

/**
 * Pen relay channel selection derived from explicit build configuration (`GOAT_PEN_CHANNEL`),
 * avoiding the legacy package-name trap where `si.goat.goat2.native` would be misclassified.
 *
 * Cutover package IDs (`si.goat.goat2.mobile` and `si.goat.goat2.mobile.dev`) are strictly
 * channel-locked so a production cutover build can never talk to a dev Pen channel and a dev
 * cutover build can never talk to a release Pen channel.
 */
enum class PenChannel(val wireName: String) {
    DEV("dev"),
    RELEASE("release"),
    ;

    companion object {
        const val PRODUCTION_CUTOVER_APP_ID = "si.goat.goat2.mobile"
        const val DEV_CUTOVER_APP_ID = "si.goat.goat2.mobile.dev"

        fun fromBuildConfig(): PenChannel =
            fromBuildConfigForApplication(
                raw = BuildConfig.GOAT_PEN_CHANNEL,
                applicationId = BuildConfig.APPLICATION_ID,
            )

        fun fromBuildConfig(raw: String): PenChannel =
            when (raw.trim().lowercase()) {
                "dev" -> DEV
                "release" -> RELEASE
                else -> throw IllegalArgumentException(
                    "Unsupported GOAT_PEN_CHANNEL value: '$raw'. Expected 'dev' or 'release'.",
                )
            }

        fun fromBuildConfigForApplication(
            raw: String,
            applicationId: String,
        ): PenChannel {
            val parsed = fromBuildConfig(raw)
            when (applicationId) {
                PRODUCTION_CUTOVER_APP_ID -> require(parsed == RELEASE) {
                    "Production cutover build ($PRODUCTION_CUTOVER_APP_ID) must use PenChannel.RELEASE, got '$raw'."
                }
                DEV_CUTOVER_APP_ID -> require(parsed == DEV) {
                    "Dev cutover build ($DEV_CUTOVER_APP_ID) must use PenChannel.DEV, got '$raw'."
                }
            }
            return parsed
        }
    }
}
