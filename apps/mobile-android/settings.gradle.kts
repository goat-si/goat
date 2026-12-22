pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "goat2-mobile-android"
include(":app")

// The terminal screen draws with libghostty-vt in every build. goat-platform-core is only on that library's test classpath.
val terminalModules = listOf("goat-platform-core", "goat-terminal-core")
terminalModules.forEach { moduleName ->
    include(":$moduleName")
    project(":$moduleName").projectDir = file("../../native/android/libs/$moduleName")
}

// Other M2-A shared Expo-free Android library modules live under ../../native/android/libs/*
// once extracted. Opt-in via -PgoatIncludeSharedNativeLibs=true when linking M2-A + M1-INT.
val includeSharedNativeLibs = providers
    .gradleProperty("goatIncludeSharedNativeLibs")
    .map(String::toBoolean)
    .orElse(false)
    .get()

if (includeSharedNativeLibs) {
    val sharedLibsRoot = file("../../native/android/libs")
    val defaultModules = listOf(
        "goat-platform-core",
        "goat-thread-feed-core",
        "goat-pen-core",
        "goat-highlights-core",
        "goat-review-diff-core",
        "goat-composer-editor-core",
        "goat-bot-roster-core",
        "goat-terminal-core",
        "goat-agent-notifications-core",
        "goat-widget-expiry-core",
    )
    val requestedModules = providers
        .gradleProperty("goatSharedNativeModules")
        .orNull
        ?.split(",")
        ?.map { it.trim() }
        ?.filter { it.isNotEmpty() }
        ?.takeIf { it.isNotEmpty() }
        ?: defaultModules
    val expectedModules = buildSet {
        addAll(requestedModules)
        if ("goat-pen-core" in requestedModules) {
            add("goat-platform-core")
            add("goat-thread-feed-core")
        }
    }
    (expectedModules - terminalModules).forEach { moduleName ->
        val moduleDir = File(sharedLibsRoot, moduleName)
        if (moduleDir.isDirectory) {
            include(":$moduleName")
            project(":$moduleName").projectDir = moduleDir
        }
    }
}
