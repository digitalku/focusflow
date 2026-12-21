//! The Dropbox refresh token, kept in the user's keyring (GNOME Keyring, or
//! the Secret portal inside Flatpak), never in the database. Items are keyed
//! by the data folder, so two instances with their own data folders (tests,
//! `FOCUSFLOW_DATA_DIR`) keep their own sign-ins.

use std::path::Path;

const LABEL: &str = "FocusFlow Dropbox sign-in";

/// The app id before 0.1.0. Sign-ins saved under it move to the current one.
const OLD_APP_ID: &str = "id.digitalku.FocusFlow";

fn attributes(app_id: &str, data_dir: &Path) -> [(&'static str, String); 3] {
    [
        ("application", app_id.to_owned()),
        ("kind", "dropbox-refresh-token".to_owned()),
        ("data-dir", data_dir.display().to_string()),
    ]
}

async fn find(
    keyring: &oo7::Keyring,
    app_id: &str,
    data_dir: &Path,
) -> Result<Option<String>, oo7::Error> {
    let items = keyring.search_items(&attributes(app_id, data_dir)).await?;
    let Some(item) = items.first() else {
        return Ok(None);
    };
    item.unlock().await?;
    let secret = item.secret().await?;
    Ok(Some(String::from_utf8_lossy(&secret).into_owned()))
}

pub async fn load(data_dir: &Path) -> Result<Option<String>, oo7::Error> {
    let keyring = oo7::Keyring::new().await?;
    keyring.unlock().await?;
    if let Some(token) = find(&keyring, crate::APP_ID, data_dir).await? {
        return Ok(Some(token));
    }
    let Some(token) = find(&keyring, OLD_APP_ID, data_dir).await? else {
        return Ok(None);
    };
    // Saved by a build from before the app id changed: keep it under the
    // current id. If that fails, the old item still works next time.
    let current = attributes(crate::APP_ID, data_dir);
    let secret = oo7::Secret::text(token.as_str());
    match keyring.create_item(LABEL, &current, secret, true).await {
        Ok(()) => {
            if let Err(e) = keyring.delete(&attributes(OLD_APP_ID, data_dir)).await {
                eprintln!("keyring: cannot remove the old sign-in: {e}");
            }
        }
        Err(e) => eprintln!("keyring: cannot move the sign-in to {}: {e}", crate::APP_ID),
    }
    Ok(Some(token))
}

pub async fn save(data_dir: &Path, token: &str) -> Result<(), oo7::Error> {
    let keyring = oo7::Keyring::new().await?;
    keyring.unlock().await?;
    keyring
        .create_item(
            LABEL,
            &attributes(crate::APP_ID, data_dir),
            oo7::Secret::text(token),
            true,
        )
        .await
}

pub async fn delete(data_dir: &Path) -> Result<(), oo7::Error> {
    let keyring = oo7::Keyring::new().await?;
    keyring.delete(&attributes(crate::APP_ID, data_dir)).await?;
    keyring.delete(&attributes(OLD_APP_ID, data_dir)).await
}
