plugins {
    id("com.android.application")
}

fun readKairoVersion(): String {
    var inWorkspacePackage = false
    for (rawLine in rootProject.file("../../Cargo.toml").readLines()) {
        val line = rawLine.trim()
        if (line.startsWith("[")) {
            inWorkspacePackage = line == "[workspace.package]"
            continue
        }
        if (!inWorkspacePackage) continue
        val match = Regex("""^version\s*=\s*"([^"]+)"$""").find(line) ?: continue
        return match.groupValues[1]
    }
    error("Missing [workspace.package] version in Cargo.toml")
}

fun androidVersionCode(version: String): Int {
    val parts = version.split(".").map { it.toIntOrNull() ?: error("Invalid Kairo version: $version") }
    require(parts.size == 3) { "Kairo version must use major.minor.patch: $version" }
    val (major, minor, patch) = parts
    require(major in 0..2100 && minor in 0..999 && patch in 0..999) {
        "Kairo version component out of range: $version"
    }
    return major * 1_000_000 + minor * 1_000 + patch
}

val kairoVersion = readKairoVersion()
val nativeOutput = layout.buildDirectory.dir("generated/jniLibs").get().asFile
val nshOutput = layout.buildDirectory.dir("generated/assets").get().asFile
val targetAbis = (System.getenv("KAIRO_ANDROID_ABIS") ?: "")
    .split(",")
    .map { it.trim() }
    .filter { it.isNotEmpty() }

android {
    namespace = "com.kairo.node"
    compileSdk = 36
    ndkVersion = "27.1.12297006"

    defaultConfig {
        applicationId = "com.kairo.node"
        minSdk = 26
        targetSdk = 36
        versionCode = androidVersionCode(kairoVersion)
        versionName = kairoVersion
        if (targetAbis.isNotEmpty()) {
            ndk {
                abiFilters += targetAbis
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("main") {
            jniLibs.directories.add(nativeOutput.absolutePath)
            assets.directories.add(nshOutput.absolutePath)
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

val buildRustJni by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the portable Rust protocol core for Android ABIs."
    workingDir = rootProject.projectDir
    commandLine("bash", "scripts/build-rust-android.sh")
    environment("KAIRO_JNI_OUT", nativeOutput.absolutePath)
}

val buildNshBundle by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the embedded NSH TSX interface."
    workingDir = rootProject.projectDir
    commandLine("bash", "scripts/build-nsh.sh")
    environment("KAIRO_NSH_OUT", nshOutput.absolutePath)
}

tasks.named("preBuild") {
    dependsOn(buildRustJni, buildNshBundle)
}

dependencies {
    implementation(
        files(
            rootProject.file(
                "../../toolchains/nsh/embed/android/nsh-embed-android/nsh.aar"
            )
        )
    )
}
