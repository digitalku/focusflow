# Releasing FocusFlow on Google Play

The owner uploads the bundle and sends the forms in Play Console. Texts and
images for the store page are in `apps/android/play`.

## 1. The upload key (once)

Play signs what users install; we sign the upload with our own key. It and its
password never go in this repository. Keep a backup of both.

```bash
keytool -genkeypair -v -keystore ~/Projects/software/private/focusflow-google-play-upload.jks -alias upload -keyalg RSA -keysize 4096 -validity 36500
```

Then add to `~/.gradle/gradle.properties` (one password for both; no comments on
these lines):

```properties
focusflowUploadStoreFile=/home/<you>/Projects/software/private/focusflow-google-play-upload.jks
focusflowUploadStorePassword=...
focusflowUploadKeyAlias=upload
focusflowUploadKeyPassword=...
```

Without them a release is signed with this computer's debug key, which Play
refuses.

## 2. A release

1. Raise `versionCode` in `apps/android/app/build.gradle.kts`; Play takes each
   number once. Raise `versionName` as the release warrants.
2. In `apps/android`: `./gradlew :app:bundleRelease`. The bundle is
   `app/build/outputs/bundle/release/app-release.aab`.
3. `keytool -printcert -jarfile <the bundle>` must show the upload key's name,
   not `CN=Android Debug`.
4. Play Console > Test and release > Testing > Closed testing: new release,
   upload, release notes, send for review.

An app installed with adb has another key: uninstall it before installing from
Play. That deletes its tasks, so sync first and check them on another device.

## 3. App content: what to answer

The declarations are the owner's to make; these follow from what the app does.

| Form | Answer |
|---|---|
| Privacy policy | `https://github.com/digitalku/focusflow/blob/main/PRIVACY.md` |
| Ads | No |
| App access | All functionality is available without special access (sync with the user's own Dropbox is optional) |
| Content rating | Category: utility, productivity or other. Every question: No |
| Target audience | 18 and over |
| News, health, financial features, government | No |
| Advertising id | Not used |
| Account creation | The app has no accounts |

**Data safety.** Nothing reaches Digitalku. With sync on, tasks go to the user's
own Dropbox. Google calls it collecting when data leaves the device, so the
careful answer is to declare it:

- Collects or shares data: yes. Encrypted in transit: yes.
- *App activity > Other user-generated content* (tasks, notes) and *Device or
  other IDs* (the random id of a syncing device): collected, not shared (the
  user starts it), optional, for app functionality.
- Users can ask for deletion: they delete it themselves (`PRIVACY.md`).

## 4. Store page

Category Productivity; the contact email is required and public.

| What | File in `apps/android/play` |
|---|---|
| Texts | `listing-en.md`, `listing-id.md` |
| Icon, 512×512 | `icon-512.png` |
| Feature graphic, 1024×500 | `feature-graphic-1024x500.png` |
| Phone screenshots, 1080×1920 | `screenshots/` (sample data) |

The graphic is drawn from `feature-graphic.html`:

```bash
firefox --headless --screenshot "$PWD/feature-graphic-1024x500.png" --window-size=1024,500 "file://$PWD/feature-graphic.html"
```

Play wants it without transparency: save it as RGB afterwards.

## 5. Testers

- A new Dropbox app links only its owner's account: in the Dropbox App Console,
  enable additional users before inviting anyone. Past 50 linked users it needs
  production status.
- A personal developer account made after 13 November 2023 needs 12 testers who
  stay opted in for 14 days in a row before it can ask for production. Invite
  more, since those who leave do not count.
