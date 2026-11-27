plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.opentune.app"
    compileSdk = 34

    defaultConfig {
        applicationId = "org.opentune.app"
        minSdk = 24
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0"

        // We ship four ABIs; the native library is built by ../build-rust.sh
        // (cargo-ndk) into src/main/jniLibs/<abi>/libopentune_ffi.so.
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64", "x86")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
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
    }
    composeOptions {
        // Matches Kotlin 1.9.24.
        kotlinCompilerExtensionVersion = "1.5.14"
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

// Guard against the bundled ECU-def assets drifting from the canonical root
// `ecudefs/` set. Runs ../sync-ecudefs.sh --check; fails the build on drift so
// a stale/missing def can't silently ship in the APK. Fix with:
//   android/sync-ecudefs.sh
val checkEcudefsSync by tasks.registering(Exec::class) {
    group = "verification"
    description = "Verify bundled assets/ecudefs match the root ecudefs/ set."
    val script = rootProject.file("sync-ecudefs.sh")
    inputs.file(script)
    inputs.dir(rootProject.file("app/src/main/assets/ecudefs"))
    inputs.dir(rootProject.file("../ecudefs"))
    commandLine("bash", script.absolutePath, "--check")
}

// Enforce the check on every build and whenever `./gradlew check` runs.
tasks.named("preBuild") { dependsOn(checkEcudefsSync) }
tasks.matching { it.name == "check" }.configureEach { dependsOn(checkEcudefsSync) }

dependencies {
    // Jetpack Compose (Material3).
    val composeBom = platform("androidx.compose:compose-bom:2024.09.00")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.9.2")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.6")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.6")
    implementation("androidx.core:core-ktx:1.13.1")

    // JNA — the runtime the UniFFI-generated Kotlin bindings use to call into
    // libopentune_ffi.so. The @aar variant bundles the JNI shim per-ABI.
    implementation("net.java.dev.jna:jna:5.14.0@aar")

    // Kotlin coroutines (background FFI calls off the main thread).
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.8.1")

    // JVM unit tests (pure Kotlin only: `./gradlew testDebugUnitTest`).
    testImplementation("junit:junit:4.13.2")
}
