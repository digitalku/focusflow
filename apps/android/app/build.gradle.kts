plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

android {
    namespace = "com.digitalku.focusflow"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    buildToolsVersion = "37.0.0"

    defaultConfig {
        applicationId = "com.digitalku.focusflow"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        // What build-native.sh builds.
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    // The Play upload key is never in this repository; its path and passwords come from
    // ~/.gradle/gradle.properties. Without them a release is signed with this computer's debug
    // key: fine for adb install, refused by Play.
    val uploadStore = providers.gradleProperty("focusflowUploadStoreFile").orNull
    if (uploadStore != null) {
        signingConfigs {
            create("upload") {
                storeFile = file(uploadStore)
                storePassword = providers.gradleProperty("focusflowUploadStorePassword").get()
                keyAlias = providers.gradleProperty("focusflowUploadKeyAlias").get()
                keyPassword = providers.gradleProperty("focusflowUploadKeyPassword").get()
            }
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.getByName(if (uploadStore != null) "upload" else "debug")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }
}

// The Rust core (crates/bridge), built before anything that packages it.
val buildNative = tasks.register<Exec>("buildNative") {
    commandLine(rootProject.file("build-native.sh").path)
}
tasks.named("preBuild") { dependsOn(buildNative) }

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons)
    implementation(libs.serialization.json)
    implementation(libs.work.runtime)
}
