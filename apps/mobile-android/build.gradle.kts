import com.android.build.gradle.LibraryExtension
import org.gradle.api.JavaVersion
import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import org.jetbrains.kotlin.gradle.tasks.KotlinCompile

plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.kotlin.android) apply false
    alias(libs.plugins.kotlin.compose) apply false
}

// Shared Android SDK / NDK defaults aligned 1:1 with `native/android/libs/build.gradle.kts`
// so `-PgoatIncludeSharedNativeLibs=true` links M2-A modules (`:goat-platform-core`,
// `:goat-pen-core`, `:goat-thread-feed-core`, etc.) without compileSdk / NDK drift.
val goatCompileSdk = 36
val goatMinSdk = 24
val goatTargetSdk = 36
val goatNdkVersion = "27.1.12297006"

extra["compileSdkVersion"] = goatCompileSdk
extra["minSdkVersion"] = goatMinSdk
extra["targetSdkVersion"] = goatTargetSdk
extra["ndkVersion"] = goatNdkVersion

subprojects {
    plugins.withId("com.android.library") {
        extensions.configure<LibraryExtension> {
            compileSdk = goatCompileSdk
            defaultConfig {
                minSdk = goatMinSdk
            }
            compileOptions {
                sourceCompatibility = JavaVersion.VERSION_17
                targetCompatibility = JavaVersion.VERSION_17
            }
            testOptions {
                targetSdk = goatTargetSdk
                unitTests.isIncludeAndroidResources = true
            }
        }
    }

    tasks.withType<KotlinCompile>().configureEach {
        compilerOptions {
            jvmTarget.set(JvmTarget.JVM_17)
        }
    }
}
