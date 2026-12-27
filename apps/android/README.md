# FocusFlow for Android

Kotlin and Jetpack Compose on top of the shared Rust code. All rules, the
database and Dropbox sync are the ones the Linux app uses.

    crates/app       edits, undo, running sync (shared with apps/linux)
    crates/bridge    one JSON call around it, and the JNI entry points
    apps/android     the UI, the Keystore for the Dropbox sign-in, WorkManager

## Build and install

Needs the Android SDK, an NDK in `~/Android/Sdk/ndk`, a JDK, and Rust with the
targets `aarch64-linux-android` and `x86_64-linux-android`
(`build-native.sh` says where it looks for them).

    echo "sdk.dir=$HOME/Android/Sdk" > local.properties
    ./gradlew :app:assembleRelease
    adb install -r app/build/outputs/apk/release/app-release.apk

Gradle runs `build-native.sh` first, which builds `crates/bridge`.

Without an upload key in `~/.gradle/gradle.properties` (`focusflowUpload…`, see
`app/build.gradle.kts`) the release is signed with this computer's debug key.
Android does not update an app to one signed with another key: before moving to
the Play build, sync with Dropbox, then uninstall this one.

## Sync

The sign-in page opens in the browser and comes back to
`http://localhost:53682/dropbox`, which the app itself listens on, as on
Linux. FocusFlow syncs when it opens, 4 seconds after a change, when the list is
pulled down, and once more on leaving it if something is not sent yet.

## Screens

From 680 dp wide (an unfolded foldable, a tablet, a phone on its side) the list
and the open task are side by side, split in the middle of the screen, where a
foldable folds. Folding or turning the device does not restart the page.

The add button opens a row in the list, with the rules of + on Linux: right
under the selected task (the one open beside the list on a wide screen, or the one
long pressed for New task below), in its project and with its start and due dates;
at the end when nothing is selected. Enter adds the
task and opens the next row under it. Leaving the row keeps what is written.
Quick entry, a sheet of its own, opens from its button at the top, the New task
shortcut, and text shared from another app. It closes once the task is added.

Long press a project, a folder or a task to focus on it (for a task: on its
project), with the rules of Linux: every list but the Inbox and the search shows
only what is in it, and new tasks go into the project in focus. The bar at the
top ends it. It is kept on this device.

More > Theme follows the system, or stays light or dark. It is kept on this
device and is not synced.

## Not here yet

Quick filter, default tags of a project, selecting several tasks,
backup and restore to a file, a home-screen widget, reminders.
