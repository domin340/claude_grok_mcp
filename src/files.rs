use std::io::Write;
use std::path::{Path, PathBuf};

/// `.grok-mcp` in the user's folder. Not in AppData, because a packaged app such as
/// Claude Desktop can be given its own separate copy of that folder.
pub fn data_folder() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let home = PathBuf::from(home);
    home.is_absolute().then(|| home.join(".grok-mcp"))
}

/// Replaces a file in one step, so a crash can't leave half of it.
pub fn replace(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(temporary, path)
}
