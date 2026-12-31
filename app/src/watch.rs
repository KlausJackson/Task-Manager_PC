//! Looks at folders. Sleeps until Windows says that something changed.

use std::path::{Path, PathBuf};

use notify::{event::ModifyKind, event::RenameMode, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Calls back for every new file in the folders. Folders that do not exist are left out.
pub fn folders(paths: &[PathBuf], found: impl Fn(PathBuf) + Send + 'static) -> Option<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To))) {
            event.paths.into_iter().filter(|path| path.is_file()).for_each(&found);
        }
    })
    .ok()?;
    let count = paths.iter().filter(|path| watcher.watch(path, RecursiveMode::NonRecursive).is_ok()).count();
    (count > 0).then_some(watcher)
}

/// Whether the program that writes a file is done with it.
pub fn is_ready(path: &Path) -> bool {
    std::fs::OpenOptions::new().read(true).write(true).open(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_are_found() {
        let folder = std::env::temp_dir().join(format!("task-watch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let watcher = folders(&[folder.clone(), folder.join("missing")], move |path| drop(sender.send(path)));
        assert!(watcher.is_some());
        std::fs::write(folder.join("a.txt"), "x").unwrap();
        let path = receiver.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(path.file_name().unwrap(), "a.txt");
        drop(watcher);
        let _ = std::fs::remove_dir_all(folder);
    }
}
