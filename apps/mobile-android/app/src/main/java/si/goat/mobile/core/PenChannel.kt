package si.goat.mobile.core

import si.goat.mobile.BuildConfig

/**
 * Pen relay channel selection derived from explicit build configuration (`GOAT_PEN_CHANNEL`),
 * avoiding the legacy package-name trap where `si.goat.goat2.native` would be misclassified.
 */
enum class PenChannel(val wireName: String) {
    DEV("dev"),
    RELEASE("release"),
    ;

    companion object {
        fun fromBuildConfig(raw: String = BuildConfig.GOAT_PEN_CHANNEL): PenChannel =
            when (raw.trim().lowercase()) {
                "dev" -> DEV
                "release" -> RELEASE
                else -> throw IllegalArgumentException(
                    "Unsupported GOAT_PEN_CHANNEL value: '$raw'. Expected 'dev' or 'release'.",
                )
            }
    }
}
