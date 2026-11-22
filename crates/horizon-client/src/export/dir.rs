use super::ExportSpec;
use crate::file_id::valid_id;
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use serde::Serialize;
use std::fmt;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

const EXPORTS: &str = "exports";

#[derive(Debug)]
pub enum DirError {
    InvalidName,
    Exists,
    Folder(io::Error),
}

impl fmt::Display for DirError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => f.write_str("invalid export name"),
            Self::Exists => f.write_str("export folder already exists"),
            Self::Folder(err) => write!(f, "could not create export folder: {err}"),
        }
    }
}

impl std::error::Error for DirError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Folder(err) => Some(err),
            _ => None,
        }
    }
}

pub struct ExportFolder {
    dir: Dir,
    path: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct ExportManifest<'a> {
    pub spec: &'a ExportSpec,
    pub state: &'a str,
    pub frames_written: u32,
    pub build: &'a str,
    pub gpu: &'a str,
}

impl ExportFolder {
    pub fn create(game_dir: &Path, name: &str) -> Result<Self, DirError> {
        if !valid_id(name) {
            return Err(DirError::InvalidName);
        }

        let game_path = game_dir.canonicalize().map_err(DirError::Folder)?;
        let game =
            Dir::open_ambient_dir(&game_path, ambient_authority()).map_err(DirError::Folder)?;
        match game.create_dir(EXPORTS) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(DirError::Folder(err)),
        }
        let exports = open_directory(&game, EXPORTS).map_err(DirError::Folder)?;
        exports.create_dir(name).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                DirError::Exists
            } else {
                DirError::Folder(err)
            }
        })?;
        let dir = open_directory(&exports, name).map_err(DirError::Folder)?;
        Ok(Self {
            dir,
            path: game_path.join(EXPORTS).join(name),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn create_new(&self, file: &str) -> io::Result<File> {
        if !valid_id(file) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid export file name",
            ));
        }
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        self.dir
            .open_with(file, &options)
            .map(cap_std::fs::File::into_std)
    }

    /// Record the final result once, including partial output from a stopped or failed export.
    pub fn write_manifest(&self, manifest: &ExportManifest<'_>) -> io::Result<()> {
        let mut json = serde_json::to_vec_pretty(manifest)?;
        json.push(b'\n');
        self.create_new("export.json")?.write_all(&json)
    }

    /// The child process needs a path for its working directory. Recheck the parent and
    /// compare the directory at that path to the handle used for our own writes.
    pub(super) fn encoder_working_dir(&self) -> io::Result<PathBuf> {
        let game_path = self
            .path
            .parent()
            .and_then(Path::parent)
            .expect("export path is a child of the exports directory");
        let name = self.path.file_name().expect("export directory has a name");
        let canonical = self.path.canonicalize()?;
        if canonical != self.path {
            return Err(folder_moved());
        }
        let game = Dir::open_ambient_dir(game_path, ambient_authority())?;
        let exports = open_directory(&game, EXPORTS)?;
        let dir = open_directory(&exports, name)?;
        let current = dir.dir_metadata()?;
        let original = self.dir.dir_metadata()?;
        if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
            return Err(folder_moved());
        }
        Ok(canonical)
    }
}

fn open_directory(parent: &Dir, name: impl AsRef<Path>) -> io::Result<Dir> {
    let dir = parent.open_dir_nofollow(name)?;
    #[cfg(windows)]
    if crate::file_id::reparse_point(&dir.try_clone()?.into_std_file().metadata()?) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "export directory is a reparse point",
        ));
    }
    Ok(dir)
}

fn folder_moved() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "export directory moved or was replaced",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn invalid_names_do_not_touch_disk() {
        let game = tempfile::tempdir().unwrap();
        for invalid in ["..", "a/b", r"a\b", "CoN.mp4"] {
            assert!(matches!(
                ExportFolder::create(game.path(), invalid),
                Err(DirError::InvalidName)
            ));
        }
        assert!(!game.path().join("exports").exists());
    }

    #[test]
    fn export_folders_and_files_are_created_only_once() {
        let game = tempfile::tempdir().unwrap();
        let folder = ExportFolder::create(game.path(), "take").unwrap();
        assert!(matches!(
            ExportFolder::create(game.path(), "take"),
            Err(DirError::Exists)
        ));

        folder
            .create_new("frame_000000.png")
            .unwrap()
            .write_all(b"original")
            .unwrap();
        let err = folder.create_new("frame_000000.png").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(folder.path().join("frame_000000.png")).unwrap(),
            b"original"
        );
        assert_eq!(
            folder.create_new("../escape").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_exports_cannot_redirect_writes() {
        let game = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let exports = game.path().join("exports");
        std::os::unix::fs::symlink(outside.path(), &exports).unwrap();
        assert!(matches!(
            ExportFolder::create(game.path(), "take"),
            Err(DirError::Folder(_))
        ));

        fs::remove_file(&exports).unwrap();
        let folder = ExportFolder::create(game.path(), "take").unwrap();
        fs::rename(folder.path(), exports.join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path(), folder.path()).unwrap();
        assert!(folder.encoder_working_dir().is_err());
        folder.create_new("frame_000000.png").unwrap();
        assert!(exports.join("moved/frame_000000.png").is_file());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn manifest_records_the_export_result() {
        use crate::export::Format;

        let game = tempfile::tempdir().unwrap();
        let folder = ExportFolder::create(game.path(), "take").unwrap();
        let spec = ExportSpec {
            name: "take".into(),
            size: [1080, 1920],
            fps: (30_000, 1001),
            frames: 0,
            format: Format::PngSequence,
            hud: true,
        };
        folder
            .write_manifest(&ExportManifest {
                spec: &spec,
                state: "stopped",
                frames_written: 9,
                build: "build-id",
                gpu: "test adapter",
            })
            .unwrap();
        let json: serde_json::Value =
            serde_json::from_reader(File::open(folder.path().join("export.json")).unwrap())
                .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "spec": {"name": "take", "size": [1080, 1920], "fps": [30_000, 1001], "frames": 0, "format": "png_sequence", "hud": true},
                "state": "stopped", "frames_written": 9, "build": "build-id", "gpu": "test adapter"
            })
        );
    }
}
