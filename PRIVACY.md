# FocusFlow — Privacy policy

*Effective 27 December 2026. Published by Digitalku.*

FocusFlow keeps your tasks on your own device. It has no account and no server
of its own. Digitalku receives nothing from it.

## What the app sends, and where

Nothing, unless you turn on sync. There are no analytics, no crash reports, no
advertising and no update check.

If you connect Dropbox, the app talks to Dropbox, and only to Dropbox, over
HTTPS. It puts these in its own folder in **your** Dropbox,
`Apps/DigitalkuFocusFlow`:

- **Your tasks, projects, folders and tags**, with their notes and dates.
- **A random id and the name of each device that syncs**, so that your devices
  can tell their changes apart and you can see which ones sync.

On Linux you can sync through a folder you pick instead. The same files go there,
and nothing goes to Dropbox from the app.

The app cannot see anything else in your Dropbox. It reads the name and email
address of the Dropbox account to show you which one is connected; they stay on
the device. What Dropbox does with the files you store there is covered by
[Dropbox's own privacy policy](https://www.dropbox.com/privacy).

## What the app keeps on the device

- Your tasks and your settings.
- When you sync, the Dropbox sign-in. On Android it is encrypted with a key held
  in the Android Keystore; on Linux it is kept in the system keyring. The app
  never sees your Dropbox password: you sign in on Dropbox's own page.

On Android none of this is included in Google's backup.

## Keeping and deleting

Your data stays until you delete it. A deleted task can be brought back for
about 30 days and is then removed; Delete now removes it at once.

- **More > Sync > Disconnect** stops the sync and removes the sign-in from the
  device.
- **Uninstalling the Android app** deletes everything it kept on the device.
- **Your Dropbox**: delete the folder `Apps/DigitalkuFocusFlow` to delete the
  synced copy, and remove FocusFlow under Settings > Connected apps to take back
  its access.

Digitalku holds no copy, so there is nothing to ask us to delete.

## Permissions

The Android app asks for the internet only, for Dropbox. Text you share to
FocusFlow from another app is used to fill in a new task, and nothing else.

## Children

FocusFlow is not directed at children and collects nothing from anybody.

## Changes

A change to this policy is published at this address, with a new effective date.

## Contact

Questions: <https://github.com/digitalku/focusflow/issues>. Issues are public, so
leave out anything private.
