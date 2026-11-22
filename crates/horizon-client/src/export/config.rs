use super::process::probe_output;
use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const CONFIG_FILE: &str = "horizon-export.txt";

#[derive(Debug)]
pub struct EncoderConfig {
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) container: &'static str,
}

#[derive(Debug)]
pub enum ConfigError {
    EncoderUnavailable,
    InvalidLine(usize),
    Read(io::Error),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EncoderUnavailable => f.write_str("export encoder is unavailable"),
            Self::InvalidLine(line) => {
                write!(f, "invalid encoder configuration at {CONFIG_FILE}:{line}")
            }
            Self::Read(err) => write!(f, "could not read {CONFIG_FILE}: {err}"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(err) => Some(err),
            _ => None,
        }
    }
}

impl EncoderConfig {
    /// Read the player's configuration. Encoder paths are absolute or relative to the
    /// game directory. Argument quotes group words, with no shell expansion.
    /// Set `allow_path_fallback` only for callers allowed to find ffmpeg in PATH.
    pub fn load(game_dir: &Path, allow_path_fallback: bool) -> Result<Self, ConfigError> {
        let path = allow_path_fallback.then(|| env::var_os("PATH")).flatten();
        Self::load_with_path(game_dir, path.as_deref())
    }

    pub(super) fn validate_output_args(&self) -> io::Result<()> {
        let has_faststart = |flags: &str| {
            flags
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .any(|flag| flag == "faststart")
        };
        if matches!(self.container, "mp4" | "mov")
            && (self
                .args
                .windows(2)
                .any(|pair| pair[0] == "-movflags" && has_faststart(&pair[1]))
                || self
                    .args
                    .iter()
                    .filter_map(|arg| arg.strip_prefix("-movflags="))
                    .any(has_faststart))
        {
            // Faststart reopens the output for reading, and bare fd: reads stdin.
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "remove +faststart from -movflags when exporting MP4 or MOV",
            ));
        }
        Ok(())
    }

    /// Check the binary at the resolved path before creating export files.
    pub(super) fn verify_fd_output(&self, timeout: Duration) -> io::Result<()> {
        let mut command = Command::new(&self.program);
        command.arg("-protocols");
        let stdout = probe_output(command, timeout).map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("could not verify encoder fd: output protocol: {err}"),
            )
        })?;
        if !supports_fd_output(&String::from_utf8_lossy(&stdout)) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "encoder does not support the fd: output protocol",
            ));
        }
        Ok(())
    }

    fn load_with_path(game_dir: &Path, search_path: Option<&OsStr>) -> Result<Self, ConfigError> {
        let config = match fs::read_to_string(game_dir.join(CONFIG_FILE)) {
            Ok(config) => config,
            Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(ConfigError::Read(err)),
        };
        let mut program = None;
        let mut args = None;
        let mut container = None;
        for (index, line) in config.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let invalid = || ConfigError::InvalidLine(index + 1);
            let (key, value) = line.split_once('=').ok_or_else(invalid)?;
            let value = value.trim();
            if value.contains('\0') {
                return Err(invalid());
            }
            match key.trim() {
                "encoder" if program.is_none() && !value.is_empty() => program = Some(value),
                "encoder_args" if args.is_none() => {
                    args = Some(shlex::split(value).ok_or_else(invalid)?)
                }
                "container" if container.is_none() => {
                    container = Some(match value {
                        "mp4" => "mp4",
                        "mkv" => "mkv",
                        "mov" => "mov",
                        "webm" => "webm",
                        _ => return Err(invalid()),
                    });
                }
                _ => return Err(invalid()),
            }
        }
        let program = match program {
            Some(path) => resolve(&game_dir.join(path)),
            None => search_path.and_then(find_ffmpeg),
        }
        .ok_or(ConfigError::EncoderUnavailable)?;
        Ok(Self {
            program,
            args: args.unwrap_or_default(),
            container: container.unwrap_or("mp4"),
        })
    }
}

fn supports_fd_output(protocols: &str) -> bool {
    protocols
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "Output:")
        .skip(1)
        .take_while(|line| !line.ends_with(':'))
        .any(|line| line == "fd")
}

fn find_ffmpeg(path: &OsStr) -> Option<PathBuf> {
    let executable = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    env::split_paths(path).find_map(|dir| resolve(&dir.join(executable)))
}

fn resolve(path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    // Rust can invoke cmd.exe implicitly for batch files on Windows.
    #[cfg(windows)]
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    Some(path)
}

#[cfg(test)]
#[test]
fn requires_fd_in_output_protocols() {
    assert!(supports_fd_output("Input:\n  file\nOutput:\n  fd\n"));
    assert!(!supports_fd_output("Input:\n  fd\nOutput:\n  pipe\n"));
    assert!(!supports_fd_output("Output:\n  fds\nInput:\n  fd\n"));
}

#[cfg(test)]
#[test]
fn rejects_faststart_for_mp4_and_mov_outputs() {
    let mut config = EncoderConfig {
        program: PathBuf::new(),
        args: Vec::new(),
        container: "mp4",
    };
    for container in ["mp4", "mov"] {
        config.container = container;
        for flags in [
            "faststart",
            "+faststart",
            "frag_keyframe+faststart",
            "+faststart+empty_moov",
            "(faststart)",
            "faststart*1",
        ] {
            config.args = vec!["-movflags".into(), flags.into()];
            let error = config.validate_output_args().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains("remove +faststart"));
        }
        config.args = vec!["-movflags=frag_keyframe+faststart".into()];
        assert!(config.validate_output_args().is_err());
        config.args = vec!["-movflags".into(), "+frag_keyframe+empty_moov".into()];
        assert!(config.validate_output_args().is_ok());
    }
    config.container = "mkv";
    config.args = vec!["-movflags".into(), "+faststart".into()];
    assert!(config.validate_output_args().is_ok());
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn resolves_only_configured_or_explicitly_allowed_encoders() {
        let game = tempfile::tempdir().unwrap();
        let bin = game.path().join("encoder program");
        std::os::unix::fs::symlink(env::current_exe().unwrap(), &bin).unwrap();
        std::os::unix::fs::symlink(&bin, game.path().join("ffmpeg")).unwrap();
        let config = game.path().join(CONFIG_FILE);
        assert!(matches!(
            EncoderConfig::load(game.path(), false),
            Err(ConfigError::EncoderUnavailable)
        ));
        let without_ffmpeg = tempfile::tempdir().unwrap();
        assert!(matches!(
            EncoderConfig::load_with_path(game.path(), Some(without_ffmpeg.path().as_os_str())),
            Err(ConfigError::EncoderUnavailable)
        ));
        let from_path =
            EncoderConfig::load_with_path(game.path(), Some(game.path().as_os_str())).unwrap();
        assert_eq!(from_path.program, bin.canonicalize().unwrap());

        fs::write(
            &config,
            "encoder=encoder program\nencoder_args=-metadata 'title=one take'\ncontainer=webm\n",
        )
        .unwrap();
        let options = EncoderConfig::load(game.path(), false).unwrap();
        assert_eq!(options.program, bin.canonicalize().unwrap());
        assert_eq!(options.args, ["-metadata", "title=one take"]);
        assert_eq!(options.container, "webm");

        fs::write(&config, "container=../mp4\n").unwrap();
        assert!(matches!(
            EncoderConfig::load(game.path(), false),
            Err(ConfigError::InvalidLine(1))
        ));
    }
}
