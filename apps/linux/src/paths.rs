//! Where the app keeps its files. `FOCUSFLOW_DATA_DIR` overrides the default
//! (`~/.local/share/focusflow`), e.g. to run a second instance against the
//! same sync folder.

use std::fs;
use std::io;
use std::path::PathBuf;

use uuid::Uuid;

pub struct Paths {
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        let data_dir = std::env::var_os("FOCUSFLOW_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| gtk::glib::user_data_dir().join("focusflow"));
        Self { data_dir }
    }

    pub fn db(&self) -> PathBuf {
        self.data_dir.join("focusflow.sqlite")
    }

    pub fn backups(&self) -> PathBuf {
        self.data_dir.join("backups")
    }

    /// The device id lives in its own file, outside the database, so a copied
    /// or restored database does not bring another device's id along
    /// (sync-design §8).
    fn device_file(&self) -> PathBuf {
        self.data_dir.join("device-id")
    }

    pub fn device_id(&self) -> io::Result<Uuid> {
        fs::create_dir_all(&self.data_dir)?;
        if let Ok(text) = fs::read_to_string(self.device_file())
            && let Ok(id) = Uuid::try_parse(text.trim())
        {
            return Ok(id);
        }
        self.new_device_id()
    }

    /// Generate and keep a new device id (after conflicted copies showed that
    /// two apps share one).
    pub fn new_device_id(&self) -> io::Result<Uuid> {
        fs::create_dir_all(&self.data_dir)?;
        let id = focusflow_core::ids::new_id();
        fs::write(self.device_file(), format!("{id}\n"))?;
        Ok(id)
    }
}
