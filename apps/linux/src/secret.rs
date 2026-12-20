//! The Dropbox refresh token, kept in the user's keyring (GNOME Keyring, or
//! the Secret portal inside Flatpak), never in the database. Items are keyed
//! by the data folder, so two instances with their own data folders (tests,
//! `FOCUSFLOW_DATA_DIR`) keep their own sign-ins.

use std::path::Path;

const LABEL: &str = "FocusFlow Dropbox sign-in";

fn attributes(data_dir: &Path) -> [(&'static str, String); 3] {
    [
        ("application", crate::APP_ID.to_owned()),
        ("kind", "dropbox-refresh-token".to_owned()),
        ("data-dir", data_dir.display().to_string()),
    ]
}

pub async fn load(data_dir: &Path) -> Result<Option<String>, oo7::Error> {
    let keyring = oo7::Keyring::new().await?;
    keyring.unlock().await?;
    let items = keyring.search_items(&attributes(data_dir)).await?;
    let Some(item) = items.first() else {
        return Ok(None);
    };
    item.unlock().await?;
    let secret = item.secret().await?;
    Ok(Some(String::from_utf8_lossy(&secret).into_owned()))
}

pub async fn save(data_dir: &Path, token: &str) -> Result<(), oo7::Error> {
    let keyring = oo7::Keyring::new().await?;
    keyring.unlock().await?;
    keyring
        .create_item(LABEL, &attributes(data_dir), oo7::Secret::text(token), true)
        .await
}

pub async fn delete(data_dir: &Path) -> Result<(), oo7::Error> {
    let keyring = oo7::Keyring::new().await?;
    keyring.delete(&attributes(data_dir)).await
}
