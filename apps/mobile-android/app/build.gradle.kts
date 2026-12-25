import groovy.json.JsonSlurper
import java.io.File
plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

fun readConfigValue(propertyName: String, envName: String): String? =
    providers.gradleProperty(propertyName).orNull?.takeIf { it.isNotBlank() }
        ?: providers.environmentVariable(envName).orNull?.takeIf { it.isNotBlank() }

val explicitVersionCode = readConfigValue("goatMobileVersionCode", "GOAT_MOBILE_BUILD_NUMBER")
    ?.toIntOrNull()
val configuredVersionCode = explicitVersionCode ?: 1
val configuredVersionName = readConfigValue("goatMobileVersionName", "GOAT_MOBILE_VERSION")
    ?: "1.0.0-native"

val releaseKeystorePath = readConfigValue("goatAndroidKeystoreFile", "GOAT_ANDROID_KEYSTORE_FILE")
val releaseKeystorePassword = readConfigValue("goatAndroidKeystorePassword", "GOAT_ANDROID_KEYSTORE_PASSWORD")
val releaseKeyAlias = readConfigValue("goatAndroidKeyAlias", "GOAT_ANDROID_KEY_ALIAS")
val releaseKeyPassword = readConfigValue("goatAndroidKeyPassword", "GOAT_ANDROID_KEY_PASSWORD")
val hasReleaseSigning = releaseKeystorePath != null &&
    releaseKeystorePassword != null &&
    releaseKeyAlias != null &&
    releaseKeyPassword != null

val includeSharedNativeLibs = providers
    .gradleProperty("goatIncludeSharedNativeLibs")
    .map(String::toBoolean)
    .orElse(false)
    .get()
// ---- Push notifications (AS-01) ----
// Firebase needs the google-services.json of our Firebase project. It is never committed. Give Gradle its path the way the
// React Native app takes it: GOAT_ANDROID_GOOGLE_SERVICES_FILE (or -PgoatAndroidGoogleServicesFile). With the file, the
// build links the Firebase SDK and writes the same string resources the google-services plugin would. Without it, the
// build has no push and its manifest does not claim any. -PgoatEnableFirebaseMessaging=false turns push off with a file,
// and =true without one is an error. A release build without push stops; :app:firebasePushReport shows the state.
class FirebaseAppConfig(val appId: String, val apiKey: String, val projectId: String, val senderId: String, val storageBucket: String?)

/** The Firebase apps in google-services.json by package name. Messages name fields and packages, never values. */
fun readFirebaseApps(file: File): Map<String, FirebaseAppConfig> {
    if (!file.isFile) throw GradleException("Push: the google-services.json given to the build does not exist: $file")
    val root = runCatching { JsonSlurper().parse(file) as Map<*, *> }.getOrNull()
        ?: throw GradleException("Push: the google-services.json given to the build is not a JSON object: $file")
    fun Any?.child(key: String): Any? = (this as? Map<*, *>)?.get(key)
    fun Any?.text(key: String): String? = child(key)?.toString()?.trim()?.takeIf { it.isNotEmpty() }
    val project = root.child("project_info")
    fun required(name: String, value: String?): String = value ?: throw GradleException("Push: google-services.json has no $name.")
    return (root["client"] as? List<*>).orEmpty().mapNotNull { client ->
        val packageName = client.child("client_info").child("android_client_info").text("package_name") ?: return@mapNotNull null
        packageName to FirebaseAppConfig(
            appId = required("mobilesdk_app_id for $packageName", client.child("client_info").text("mobilesdk_app_id")),
            apiKey = required("api_key for $packageName", (client.child("api_key") as? List<*>).orEmpty().firstNotNullOfOrNull { it.text("current_key") }),
            projectId = required("project_id", project.text("project_id")),
            senderId = required("project_number", project.text("project_number")),
            storageBucket = project.text("storage_bucket"),
        )
    }.toMap()
}

val googleServicesPath = readConfigValue("goatAndroidGoogleServicesFile", "GOAT_ANDROID_GOOGLE_SERVICES_FILE")
val useDirectFirebaseMessaging = providers.gradleProperty("goatEnableFirebaseMessaging").orNull?.trim()
    ?.takeIf { it.isNotEmpty() }?.toBoolean() ?: (googleServicesPath != null)
val firebaseApps: Map<String, FirebaseAppConfig> = when {
    !useDirectFirebaseMessaging -> emptyMap()
    googleServicesPath != null -> readFirebaseApps(rootProject.file(googleServicesPath))
    else -> throw GradleException(
        "Push: goatEnableFirebaseMessaging=true needs our google-services.json. Set GOAT_ANDROID_GOOGLE_SERVICES_FILE to its path.",
    )
}

/** Why [packageName] cannot receive pushes in this build, or null when it can. */
fun firebaseProblem(packageName: String): String? = when {
    packageName in firebaseApps -> null
    useDirectFirebaseMessaging -> "google-services.json has no Android app $packageName (it has: ${firebaseApps.keys.sorted().joinToString()}). Add it to the Firebase project and download the file again."
    googleServicesPath != null -> "goatEnableFirebaseMessaging=false turns push off."
    else -> "no google-services.json was given. Set GOAT_ANDROID_GOOGLE_SERVICES_FILE to its path."
}

// Native UniFFI Kotlin bindings & .so locations (used directly when standalone, or via
// `:goat-pen-core` when `-PgoatIncludeSharedNativeLibs=true` to avoid duplicate classes).
val repoRootDir = rootDir.parentFile?.parentFile
val goatPenRsModuleDir = repoRootDir?.let { File(it, "native/goat-pen-rs") }
val configuredBindingsDir = readConfigValue("goatPenRsBindingsDir", "GOAT_PEN_RS_BINDINGS_DIR")
    ?.let { File(it) }
    ?: listOfNotNull(
        goatPenRsModuleDir?.let { File(it, "android/bindings") },
        goatPenRsModuleDir?.let { File(it, "generated") },
    ).firstOrNull { File(it, "expo/modules/goatpenrs/core/goat_client_core.kt").isFile }
val configuredJniLibsDir = readConfigValue("goatPenRsJniLibsDir", "GOAT_PEN_RS_JNILIBS_DIR")
    ?.let { File(it) }
    ?: goatPenRsModuleDir?.let { File(it, "android/src/main/jniLibs") }
val standaloneBindingsFile = configuredBindingsDir?.let {
    File(it, "expo/modules/goatpenrs/core/goat_client_core.kt")
}
val hasStandaloneUniFfiBindings = standaloneBindingsFile?.isFile == true
fun hasWave2AndWave3UniFfiExports(file: File?): Boolean {
    if (file == null || !file.isFile) return false
    var hasSettings = false
    var hasMediaStudio = false
    var hasDiskCache = false
    var hasDeviceStream = false
    var hasLiveVoiceV2 = false
    var hasRoutedRpc = false
    var hasRemoteCatalog = false
    var hasRouteHostFrame = false
    file.useLines { lines ->
        for (line in lines) {
            if (!hasSettings && line.contains("open class SettingsSuiteStoreHandle")) hasSettings = true
            if (!hasMediaStudio && line.contains("open class MediaStudioStoreHandle")) hasMediaStudio = true
            if (!hasDiskCache && line.contains("open class PenMediaDiskCache")) hasDiskCache = true
            if (!hasDeviceStream && line.contains("open class DeviceStreamSessionHandle")) hasDeviceStream = true
            if (!hasLiveVoiceV2 && line.contains("open class LiveVoiceV2TransportHandle")) hasLiveVoiceV2 = true
            if (!hasRoutedRpc && (line.contains("fun `wireBuildRoutedRpcEnvelope`(") || line.contains("fun wireBuildRoutedRpcEnvelope("))) {
                hasRoutedRpc = true
            }
            if (!hasRemoteCatalog && (line.contains("fun `remoteCatalogLookupCardMetadata`(") || line.contains("fun remoteCatalogLookupCardMetadata("))) {
                hasRemoteCatalog = true
            }
            if (!hasRouteHostFrame && (line.contains("fun `routeHostFrameJson`(") || line.contains("fun routeHostFrameJson("))) {
                hasRouteHostFrame = true
            }
            if (hasSettings && hasMediaStudio && hasDiskCache &&
                hasDeviceStream && hasLiveVoiceV2 && hasRoutedRpc && hasRemoteCatalog && hasRouteHostFrame
            ) {
                return@useLines
            }
        }
    }
    return hasSettings && hasMediaStudio && hasDiskCache &&
        hasDeviceStream && hasLiveVoiceV2 && hasRoutedRpc && hasRemoteCatalog && hasRouteHostFrame
}

// Every Wave 20-R UniFFI export (63), named by its generated scaffolding symbol
// (`uniffi_goat2_client_ffi_fn_<marker>`): unique even for methods such as `snapshot` or `reset`.
// Bindings that lack any of them compile `src/uniffiStub` and fail `verifyGoatNativeFfiArtifacts`.
apply(from = "uniffi-exports.gradle.kts")
@Suppress("UNCHECKED_CAST")
val requiredUniFfiExports = extra["goatRequiredUniFfiExports"] as List<String>
val wave20UniFfiSymbolRegex = Regex("""uniffi_goat2_client_ffi_fn_((?:func|method|constructor)_\w+)""")
fun missingWave20UniFfiExports(file: File?): List<String> {
    if (file == null || !file.isFile) return requiredUniFfiExports
    val missing = requiredUniFfiExports.toMutableSet()
    file.useLines { lines ->
        for (line in lines) {
            if (missing.isEmpty()) return@useLines
            wave20UniFfiSymbolRegex.findAll(line).forEach { missing.remove(it.groupValues[1]) }
        }
    }
    return missing.toList()
}
val missingWave20StandaloneExports = missingWave20UniFfiExports(standaloneBindingsFile)
val hasWave2StandaloneUniFfiBindings = hasStandaloneUniFfiBindings &&
    hasWave2AndWave3UniFfiExports(standaloneBindingsFile) &&
    missingWave20StandaloneExports.isEmpty()

// Emulator + physical device ABI matrix: `x86_64` is required for the `goat-dev` Android
// emulator alongside `arm64-v8a` for physical devices.
val configuredNativeAbis = readConfigValue("goatPenRsAbis", "GOAT_PEN_RS_ANDROID_ABIS")
    ?.split(",")
    ?.map { it.trim() }
    ?.filter { it.isNotEmpty() }
val defaultRequiredNativeAbis = listOf("arm64-v8a", "x86_64")
val requiredNativeAbis = configuredNativeAbis?.takeIf { it.isNotEmpty() }
    ?: defaultRequiredNativeAbis

// The retired RN Dev client (tag archive-rn-mobile-legacy-20261223, expo-template-bare-minimum@58.0.40) signed debug APKs with its own
// `android/app/debug.keystore` (alias `androiddebugkey`, SHA-1 5E:8F:16:06:2E:A3:CD:2C:4A:0D:54:78:76:BA:A6:F3:8C:AB:F6:25`),
// NOT the machine-local `~/.android/debug.keystore` used by AGP's default debug signingConfig.
// Installing `devCutoverDebug` over RN Dev (`si.goat.goat2.mobile.dev`) via `adb install -r` requires
// matching that keystore, otherwise Android refuses the upgrade with INSTALL_FAILED_UPDATE_INCOMPATIBLE.
val explicitDevCutoverKeystorePath = readConfigValue(
    "goatAndroidDevCutoverKeystoreFile",
    "GOAT_ANDROID_DEV_CUTOVER_KEYSTORE_FILE",
)
val devCutoverDebugKeystoreFile: File? = explicitDevCutoverKeystorePath?.let { File(it) }
val devCutoverDebugKeystorePassword = readConfigValue(
    "goatAndroidDevCutoverKeystorePassword",
    "GOAT_ANDROID_DEV_CUTOVER_KEYSTORE_PASSWORD",
) ?: "android"
val devCutoverDebugKeyAlias = readConfigValue(
    "goatAndroidDevCutoverKeyAlias",
    "GOAT_ANDROID_DEV_CUTOVER_KEY_ALIAS",
) ?: "androiddebugkey"
val devCutoverDebugKeyPassword = readConfigValue(
    "goatAndroidDevCutoverKeyPassword",
    "GOAT_ANDROID_DEV_CUTOVER_KEY_PASSWORD",
) ?: "android"

android {
    namespace = "si.goat.mobile"
    compileSdk = 36
    ndkVersion = rootProject.extra["ndkVersion"] as String

    defaultConfig {
        applicationId = "si.goat.goat2.native"
        minSdk = 24
        targetSdk = 36
        versionCode = configuredVersionCode
        versionName = configuredVersionName

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        vectorDrawables {
            useSupportLibrary = true
        }
        if (!configuredNativeAbis.isNullOrEmpty()) {
            ndk {
                abiFilters += configuredNativeAbis
            }
        }
    }

    val hasSharedPenCoreModule = rootProject.findProject(":goat-pen-core") != null
    val sharedPenCoreBindingsFile = if (hasSharedPenCoreModule) {
        // Mirror `native/android/libs/goat-pen-core/build.gradle.kts`: that module resolves
        // UniFFI Kotlin bindings strictly from `-PgoatPenRsBindingsDir` or `android/bindings`
        // (never env vars and never `generated/`). Matching its exact lookup avoids flipping
        // `:app` to `uniffiDirect` when `:goat-pen-core` compiled zero UniFFI classes.
        val sharedBindingsDir = providers.gradleProperty("goatPenRsBindingsDir").orNull
            ?.takeIf { it.isNotBlank() }
            ?.let { File(it) }
            ?: goatPenRsModuleDir?.let { File(it, "android/bindings") }
        sharedBindingsDir
            ?.let { File(it, "expo/modules/goatpenrs/core/goat_client_core.kt") }
            ?.takeIf { it.isFile }
    } else {
        null
    }
    val hasWave2SharedUniFfiBindings = hasWave2AndWave3UniFfiExports(sharedPenCoreBindingsFile) &&
        missingWave20UniFfiExports(sharedPenCoreBindingsFile).isEmpty()
    val useDirectUniFfiBindings = if (hasSharedPenCoreModule) {
        hasWave2SharedUniFfiBindings
    } else {
        hasWave2StandaloneUniFfiBindings
    }

    sourceSets {
        getByName("main") {
            // Gate standalone UniFFI sources on `:goat-pen-core` absence so `:app` and
            // `:goat-pen-core` never compile duplicate `expo.modules.goatpenrs.core.*` classes.
            if (!hasSharedPenCoreModule) {
                if (hasStandaloneUniFfiBindings) {
                    java.srcDir(configuredBindingsDir!!)
                }
                if (configuredJniLibsDir != null && configuredJniLibsDir.isDirectory) {
                    jniLibs.srcDir(configuredJniLibsDir)
                }
            }
            // Compile-time Wave-2 UniFFI activation (zero reflection, 100% R8-safe):
            // compiles direct `expo.modules.goatpenrs.core.*` bindings whenever Wave-2 UniFFI
            // sources are linked (all signed releases & Wave-2 native builds), and compiles the
            // no-op stub seam only when Wave-2 UniFFI bindings are absent (headless CI or pre-Wave-2
            // Rust trees prior to PR #6888).
            java.srcDir(if (useDirectUniFfiBindings) "src/uniffiDirect/java" else "src/uniffiStub/java")
            if (!useDirectUniFfiBindings) java.srcDir("src/coreStandIn/java")
            // Compile-time Firebase token provider seam (zero reflection, 100% R8-safe).
            java.srcDir(if (useDirectFirebaseMessaging) "src/firebaseDirect/java" else "src/firebaseStub/java")
        }
    }

    if (useDirectUniFfiBindings) {
        sourceSets.getByName("test").java.srcDir("src/coreStandIn/java")
    }
    // Play App Signing / Beta keystore continuity: release signing is supplied exclusively via
    // Gradle properties or CI environment variables (never committed). Without them, release builds
    // remain unsigned rather than silently signing with a debug key.
    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = File(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
        if (devCutoverDebugKeystoreFile != null) {
            create("devCutoverDebug") {
                storeFile = devCutoverDebugKeystoreFile
                storePassword = devCutoverDebugKeystorePassword
                keyAlias = devCutoverDebugKeyAlias
                keyPassword = devCutoverDebugKeyPassword
            }
        }
    }

    flavorDimensions += "channel"
    productFlavors {
        // Side-by-side preview app (M2-M4): installs alongside RN si.goat.goat2.mobile
        // while targeting PenChannel.RELEASE (production relay infrastructure).
        create("preview") {
            dimension = "channel"
            isDefault = true
            applicationId = "si.goat.goat2.native"
            manifestPlaceholders["appName"] = "GOAT2"
            manifestPlaceholders["appScheme"] = "goat2-native"
            manifestPlaceholders["rnAppScheme"] = "goat2-preview"
            // The same schemes for code: link parsing and the pairing helper text read them.
            buildConfigField("String", "APP_SCHEME", "\"goat2-native\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2-preview\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"release\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"preview\"")
        }

        // Local development flavor: targets PenChannel.DEV.
        create("dev") {
            dimension = "channel"
            applicationId = "si.goat.goat2.native.dev"
            manifestPlaceholders["appName"] = "GOAT 2 Native Dev"
            manifestPlaceholders["appScheme"] = "goat2-native-dev"
            manifestPlaceholders["rnAppScheme"] = "goat2-dev"
            // The same schemes for code: link parsing and the pairing helper text read them.
            buildConfigField("String", "APP_SCHEME", "\"goat2-native-dev\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2-dev\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"dev\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"dev\"")
        }

        // Dev cutover flavor: matches RN apps/mobile development identity (`si.goat.goat2.mobile.dev`,
        // scheme `goat2-dev`, PenChannel.DEV) so installing over RN Dev preserves SharedPreferences
        // (`SecureStore.xml`) and `noBackupFilesDir/goat-conversation-cache`.
        create("devCutover") {
            dimension = "channel"
            applicationId = "si.goat.goat2.mobile.dev"
            manifestPlaceholders["appName"] = "GOAT 2 Dev"
            manifestPlaceholders["appScheme"] = "goat2-dev"
            manifestPlaceholders["rnAppScheme"] = "goat2-dev"
            // The same schemes for code (RN development identity, mobileAppIdentity.ts:21-27).
            buildConfigField("String", "APP_SCHEME", "\"goat2-dev\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2-dev\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"dev\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"devCutover\"")
        }

        // M5 cutover flavor: assumes si.goat.goat2.mobile in place with Play App Signing continuity.
        create("production") {
            dimension = "channel"
            applicationId = "si.goat.goat2.mobile"
            manifestPlaceholders["appName"] = "GOAT2"
            manifestPlaceholders["appScheme"] = "goat2"
            manifestPlaceholders["rnAppScheme"] = "goat2"
            // The same schemes for code: link parsing and the pairing helper text read them.
            buildConfigField("String", "APP_SCHEME", "\"goat2\"")
            buildConfigField("String", "RN_APP_SCHEME", "\"goat2\"")
            buildConfigField("String", "GOAT_PEN_CHANNEL", "\"release\"")
            buildConfigField("String", "GOAT_APP_CHANNEL", "\"production\"")
        }
    }

    // The string resources Firebase reads at launch, and the messaging service, only where the app exists in Firebase.
    productFlavors.forEach { flavor ->
        val firebase = firebaseApps[flavor.applicationId]
        flavor.manifestPlaceholders["firebaseMessagingEnabled"] = (firebase != null).toString()
        if (firebase != null) {
            flavor.resValue("string", "google_app_id", firebase.appId)
            flavor.resValue("string", "google_api_key", firebase.apiKey)
            flavor.resValue("string", "gcm_defaultSenderId", firebase.senderId)
            flavor.resValue("string", "project_id", firebase.projectId)
            firebase.storageBucket?.let { flavor.resValue("string", "google_storage_bucket", it) }
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
            isShrinkResources = false
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        // Required for Android 15+ 16 KB ELF page-size alignment of uncompressed .so libraries
        // (libgoat2_client_ffi.so, libjnidispatch.so, libghostty-vt, libgoat_highlights).
        // Native C/Rust .so targets linked into this app must pass -Wl,-z,max-page-size=16384.
        jniLibs {
            useLegacyPackaging = false
        }
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
        }
    }
}

apply(from = "compose-stability.gradle.kts")
val composeStabilityConfigFile = layout.buildDirectory.file("generated/compose/stability-config.conf")
val generateComposeStabilityConfig = tasks.named("generateComposeStabilityConfig")

composeCompiler {
    stabilityConfigurationFiles.add(
        generateComposeStabilityConfig.flatMap { composeStabilityConfigFile },
    )
}

tasks.withType<org.jetbrains.kotlin.gradle.tasks.KotlinCompile>().configureEach {
    dependsOn(generateComposeStabilityConfig)
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.core.splashscreen)
    implementation(libs.androidx.profileinstaller)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.security.crypto)
    implementation(libs.androidx.biometric)
    // MainActivity is a FragmentActivity. Biometric alone brings fragment 1.2.5, which crashes on every permission request.
    implementation(libs.androidx.fragment)
    // Fold and hinge posture for the adaptive workspace (ui/adaptive/WindowFoldObserver.kt only).
    implementation(libs.androidx.window)
    implementation(libs.kotlinx.coroutines.android)

    // Pinned 16 KB page-aligned JNA runtime required for UniFFI Rust bindings (M1-INT).
    implementation("net.java.dev.jna:jna:${libs.versions.jna.get()}@aar")

    if (useDirectFirebaseMessaging) {
        implementation(libs.firebase.messaging)
    }

    // Terminal emulation: libghostty-vt with its canvas view (native/android/libs/goat-terminal-core).
    implementation(project(":goat-terminal-core"))

    if (includeSharedNativeLibs) {
        if (findProject(":goat-platform-core") != null) {
            implementation(project(":goat-platform-core"))
        }
        if (findProject(":goat-thread-feed-core") != null) {
            implementation(project(":goat-thread-feed-core"))
        }
        if (findProject(":goat-pen-core") != null) {
            implementation(project(":goat-pen-core"))
        }
    }

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.extended)

    debugImplementation(libs.androidx.compose.ui.tooling)

    testImplementation(libs.junit)
    testImplementation(libs.robolectric)
    testImplementation(libs.androidx.test.core)
    testImplementation(libs.kotlinx.coroutines.test)
}

// Verifies standalone or shared UniFFI bindings + .so libraries (including `x86_64` for the
// `goat-dev` emulator and `arm64-v8a` for physical devices) when `-PgoatRequireNativeFfi=true`.
val requireNativeFfi = providers
    .gradleProperty("goatRequireNativeFfi")
    .map(String::toBoolean)
    .orElse(false)
    .get()

val verifyGoatNativeFfiArtifacts = tasks.register("verifyGoatNativeFfiArtifacts") {
    group = "verification"
    description = "Verifies UniFFI Kotlin bindings and libgoat2_client_ffi.so exist for all required ABIs (default: arm64-v8a, x86_64)."
    inputs.property("requiredNativeAbis", requiredNativeAbis)
    doLast {
        val missing = mutableListOf<String>()
        if (!hasStandaloneUniFfiBindings) {
            missing += "Kotlin UniFFI bindings (expo/modules/goatpenrs/core/goat_client_core.kt)"
        } else if (!hasWave2AndWave3UniFfiExports(standaloneBindingsFile)) {
            missing += "Wave-2/3/19-R UniFFI exports in goat_client_core.kt (SettingsSuiteStoreHandle / MediaStudioStoreHandle / PenMediaDiskCache / DeviceStreamSessionHandle / LiveVoiceV2TransportHandle / wireBuildRoutedRpcEnvelope / remoteCatalogLookupCardMetadata / routeHostFrameJson missing)"
        }
        if (hasStandaloneUniFfiBindings && missingWave20StandaloneExports.isNotEmpty()) {
            missing += "Wave 20-R / 21-R UniFFI exports in goat_client_core.kt (${missingWave20StandaloneExports.joinToString(" / ")} missing)"
        }
        val jniDir = configuredJniLibsDir
        for (abi in requiredNativeAbis) {
            val soFile = jniDir?.let { File(it, "$abi/libgoat2_client_ffi.so") }
            if (soFile == null || !soFile.isFile) {
                missing += "$abi/libgoat2_client_ffi.so (${soFile?.path ?: "unconfigured jniLibs dir"})"
            }
        }
        if (missing.isNotEmpty()) {
            throw GradleException(
                "app: missing native FFI artifacts: ${missing.joinToString(", ")}. " +
                    "Build them with GOAT_PEN_RS_ANDROID_ABIS=${requiredNativeAbis.joinToString(",")} " +
                    "native/goat-pen-rs/scripts/build-goat-pen-rs.sh android.",
            )
        }
    }
}

if (requireNativeFfi && rootProject.findProject(":goat-pen-core") == null) {
    tasks.matching { it.name.startsWith("assemble") || it.name.startsWith("bundle") }
        .configureEach { dependsOn(verifyGoatNativeFfiArtifacts) }
}

// A release without push looks fine until someone waits for an alert (Beta .22 shipped like that), so it stops here before
// anything is compiled. -PgoatAllowReleaseWithoutPush=true builds one without push on purpose and prints a warning.
val allowReleaseWithoutPush = providers.gradleProperty("goatAllowReleaseWithoutPush").map(String::toBoolean).orElse(false).get()
android.productFlavors.forEach { flavor ->
    val variant = flavor.name.replaceFirstChar(Char::uppercase) + "Release"
    val packageName = checkNotNull(flavor.applicationId)
    val verifyPush = tasks.register("verify${variant}Push") {
        group = "verification"
        description = "Fails when the ${flavor.name} release could not receive push notifications."
        doLast {
            val problem = firebaseProblem(packageName) ?: return@doLast
            val message = "Push: the ${flavor.name} release ($packageName) could not receive notifications: $problem"
            if (!allowReleaseWithoutPush) throw GradleException("$message To build it without push on purpose: -PgoatAllowReleaseWithoutPush=true.")
            logger.warn(message)
        }
    }
    val packaging = setOf("assemble$variant", "bundle$variant", "package$variant", "package${variant}Bundle")
    tasks.matching { it.name in packaging }.configureEach { dependsOn(verifyPush) }
    tasks.matching { it.name == "pre${variant}Build" }.configureEach { mustRunAfter(verifyPush) }
}

tasks.register("firebasePushReport") {
    group = "help"
    description = "Prints for each flavor whether this build configuration can receive push notifications."
    val lines = android.productFlavors.map { "${it.name} (${it.applicationId}): " + (firebaseProblem(checkNotNull(it.applicationId))?.let { why -> "OFF, $why" } ?: "ON") }
    doLast { lines.forEach { println(it) } }
}

// Attach the RN Dev debug keystore ONLY to the `devCutoverDebug` variant (never release, never preview/dev/production).
androidComponents {
    onVariants(selector().withFlavor("channel" to "devCutover").withBuildType("debug")) { variant ->
        if (devCutoverDebugKeystoreFile != null) {
            variant.signingConfig.setConfig(android.signingConfigs.getByName("devCutoverDebug"))
        }
    }
}

tasks.matching { it.name == "assembleDevCutoverDebug" }.configureEach {
    doFirst {
        if (explicitDevCutoverKeystorePath != null) {
            require(File(explicitDevCutoverKeystorePath).isFile) {
                "Configured devCutover keystore does not exist: $explicitDevCutoverKeystorePath"
            }
        } else if (devCutoverDebugKeystoreFile == null) {
            logger.warn(
                "devCutoverDebug is falling back to machine-local ~/.android/debug.keystore because " +
                    "goatAndroidDevCutoverKeystoreFile is unset. " +
                    "Upgrading in-place over RN Dev (si.goat.goat2.mobile.dev) requires matching RN's debug.keystore " +
                    "(SHA-1 5E:8F:16:06:2E:A3:CD:2C:4A:0D:54:78:76:BA:A6:F3:8C:AB:F6:25) or adb install -r will fail " +
                    "with INSTALL_FAILED_UPDATE_INCOMPATIBLE.",
            )
        }
    }
}

extra["goatExplicitVersionCode"] = explicitVersionCode
apply(from = "verification.gradle.kts")


// Hosted CI only (GitHub Actions sets CI=true). The hosted Native Android job builds the three flavors from scratch
// in one run, and all Kotlin compile tasks share one Kotlin daemon: with three large compilations at once that
// daemon ran out of its 4 GB heap (runs 50444216277 and 50450296545). On CI the Kotlin compile tasks therefore take
// one shared slot at a time and their daemon gets 6 GB: Gradle 4 GB + Kotlin 6 GB stays well inside the 16 GB
// runner and leaves room for the test JVMs. Shared build hosts use the same sizes from gradle.properties, without the slot.
abstract class KotlinCompileSlot : org.gradle.api.services.BuildService<org.gradle.api.services.BuildServiceParameters.None>
if (System.getenv("CI") == "true") {
    val kotlinCompileSlot = gradle.sharedServices.registerIfAbsent("kotlinCompileSlot", KotlinCompileSlot::class.java) {
        maxParallelUsages.set(1)
    }
    tasks.withType<org.jetbrains.kotlin.gradle.tasks.KotlinCompile>().configureEach {
        usesService(kotlinCompileSlot)
        kotlinDaemonJvmArguments.set(listOf("-Xmx6g", "-XX:MaxMetaspaceSize=1g", "-Dfile.encoding=UTF-8"))
    }
}
