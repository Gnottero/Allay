plugins {
    id("com.android.application") version "9.5.3"
    // Must match the Kotlin that AGP brings.
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.10"
}

android {
    namespace = "io.github.gnottero.allay"
    compileSdk = 37
    defaultConfig {
        applicationId = "io.github.gnottero.allay"
        minSdk = 33
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        // The phone is arm64; the Rust library is built for that alone. The
        // emulator check passes -Pabis=arm64-v8a,x86_64 to run on a PC.
        val abis = providers.gradleProperty("abis").getOrElse("arm64-v8a")
        ndk { abiFilters += abis.split(",") }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            // Android's own rules keep what the system reads back by
            // reflection, such as each Parcelable's CREATOR: without them a
            // screen restored after its process was killed crashes (#82).
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            // The debug key only so that the APK installs for testing. The
            // real signing key and the release process belong to #65.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
    // Libraries stay compressed in the APK, which counts against the 10 MB.
    packaging { jniLibs { useLegacyPackaging = true } }
    // Kotlin that UniFFI generates from the Rust library; see
    // scripts/build-android.sh, which also puts the library in jniLibs.
    sourceSets["main"].kotlin.directories.add("build/generated/uniffi")
}

dependencies {
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    // The settings screen (#60).
    implementation(platform("androidx.compose:compose-bom:2026.09.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.0")
}
