import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
}

val keystoreProps = Properties().apply {
    val propsFile = rootProject.file("keystore.properties")
    if (propsFile.isFile) {
        propsFile.reader(Charsets.UTF_8).use { load(it) }
    }
}

fun resolveSigningProp(propName: String): String? {
    return (project.findProperty(propName) as? String)?.takeIf { it.isNotBlank() }
        ?: keystoreProps.getProperty(propName)?.takeIf { it.isNotBlank() }
}

val includeX86_64 = project.findProperty("includeX86_64") == "true"

android {
    namespace = "cn.bin.busic"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }

    defaultConfig {
        applicationId = "cn.bin.busic"
        minSdk = 34
        targetSdk = 36
        versionCode = 3
        versionName = "1.2"

        ndk {
            abiFilters += if (includeX86_64) {
                listOf("arm64-v8a", "x86_64")
            } else {
                listOf("arm64-v8a")
            }
        }
    }

    val releaseStorePath = resolveSigningProp("storeFile")
    val releaseStorePassword = resolveSigningProp("storePassword")
    val releaseKeyAlias = resolveSigningProp("keyAlias")
    val releaseKeyPassword = resolveSigningProp("keyPassword")
    val hasReleaseSigning = !releaseStorePath.isNullOrBlank() &&
        !releaseStorePassword.isNullOrBlank() &&
        !releaseKeyAlias.isNullOrBlank() &&
        !releaseKeyPassword.isNullOrBlank() &&
        file(releaseStorePath).isFile

    signingConfigs {
        if (hasReleaseSigning) {
            create("dhaohao") {
                storeFile = file(releaseStorePath!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("dhaohao")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }

    buildFeatures {
        // Required by android-activity (game-activity): do NOT enable prefab C++ glue.
        prefab = false
    }
}

base {
    archivesName.set("Busic_v${android.defaultConfig.versionName}")
}

androidComponents {
    onVariants { variant ->
        val buildType = variant.buildType
        val isRelease = buildType == "release"
        variant.outputs.forEach { output ->
            output.outputFileName.set(
                output.versionName.map { ver ->
                    if (isRelease) {
                        "Busic_v$ver.apk"
                    } else {
                        "Busic_v${ver}-${buildType}.apk"
                    }
                }
            )
        }
    }
}

val skipRustBuild = project.findProperty("skipRustBuild") == "true"

val buildRustDebug by tasks.registering(Exec::class) {
    onlyIf { !skipRustBuild }
    workingDir = rootProject.projectDir
    val args = mutableListOf("cargo", "ndk", "-t", "arm64-v8a")
    if (includeX86_64) {
        args.addAll(listOf("-t", "x86_64"))
    }
    args.addAll(listOf("-P", "34", "-o", "app/src/main/jniLibs", "build", "--lib", "-p", "busic-app"))
    commandLine(args)
}

val buildRustRelease by tasks.registering(Exec::class) {
    onlyIf { !skipRustBuild }
    workingDir = rootProject.projectDir
    val args = mutableListOf("cargo", "ndk", "-t", "arm64-v8a")
    if (includeX86_64) {
        args.addAll(listOf("-t", "x86_64"))
    }
    args.addAll(listOf("-P", "34", "-o", "app/src/main/jniLibs", "build", "--release", "--lib", "-p", "busic-app"))
    commandLine(args)
}

tasks.configureEach {
    if (name == "mergeDebugJniLibFolders") {
        dependsOn(buildRustDebug)
    } else if (name == "mergeReleaseJniLibFolders") {
        dependsOn(buildRustRelease)
    }
}

dependencies {
    implementation(libs.androidx.appcompat)
    implementation(libs.androidx.core)
    implementation(libs.androidx.games.activity)
    implementation(libs.onnx.runtime.android)
}
