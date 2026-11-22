use super::{EncoderConfig, ExportFolder};
use std::io::{self, BufWriter, Write as _};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub trait FrameSink: Send {
    /// Write one packed RGB8 frame. Returns bytes written to the file or pipe.
    fn write(&mut self, index: u32, size: [u32; 2], rgb: &[u8]) -> io::Result<u64>;
    fn finish(self: Box<Self>) -> io::Result<()>;
}

pub struct PngSequence {
    folder: Arc<ExportFolder>,
}

impl PngSequence {
    pub fn new(folder: Arc<ExportFolder>) -> Self {
        Self { folder }
    }
}

impl FrameSink for PngSequence {
    fn write(&mut self, index: u32, size: [u32; 2], rgb: &[u8]) -> io::Result<u64> {
        check_frame(size, rgb)?;
        let mut file = self.folder.create_new(&format!("frame_{index:06}.png"))?;
        let mut encoder = png::Encoder::new(BufWriter::new(&mut file), size[0], size[1]);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgb)?;
        writer.finish()?;
        Ok(file.metadata()?.len())
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        Ok(())
    }
}

pub struct EncoderPipe {
    child: Child,
    stdin: Option<ChildStdin>,
    size: [u32; 2],
}

impl EncoderPipe {
    pub fn spawn(
        folder: &ExportFolder,
        config: &EncoderConfig,
        size: [u32; 2],
        fps: (u32, u32),
    ) -> io::Result<Self> {
        let log = folder.create_new("encoder.log")?;
        let mut command = Command::new(&config.program);
        command
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-s"])
            .arg(format!("{}x{}", size[0], size[1]))
            .arg("-r")
            .arg(format!("{}/{}", fps.0, fps.1))
            .args(["-i", "-", "-an"])
            .args(&config.args)
            .arg(format!("video.{}", config.container))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log);
        let mut child = command.current_dir(folder.encoder_working_dir()?).spawn()?;
        let stdin = child.stdin.take();
        Ok(Self { child, stdin, size })
    }

    fn wait_for_exit(&mut self) -> io::Result<ExitStatus> {
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.terminate();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "encoder did not exit within 60 seconds",
                ));
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    fn terminate(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl FrameSink for EncoderPipe {
    fn write(&mut self, _index: u32, size: [u32; 2], rgb: &[u8]) -> io::Result<u64> {
        if size != self.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "encoder frame size changed",
            ));
        }
        check_frame(size, rgb)?;
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "encoder stdin is closed"))?;
        match stdin.write_all(rgb) {
            Ok(()) => Ok(rgb.len() as u64),
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => {
                let details = match self.wait_for_exit() {
                    Ok(status) => format!("encoder closed stdin ({status})"),
                    Err(err) => format!("encoder closed stdin: {err}"),
                };
                Err(io::Error::new(io::ErrorKind::BrokenPipe, details))
            }
            Err(err) => Err(err),
        }
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        let status = self.wait_for_exit()?;
        if !status.success() {
            return Err(io::Error::other(format!("encoder failed ({status})")));
        }
        Ok(())
    }
}

impl Drop for EncoderPipe {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn check_frame([width, height]: [u32; 2], rgb: &[u8]) -> io::Result<()> {
    let len = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(3));
    if rgb.is_empty() || len != Some(rgb.len() as u64) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame is not packed RGB8 at the stated size",
        ));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::export::Writer;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::{RecvTimeoutError, channel};

    #[test]
    fn encoder_early_exit_reports_status_from_write_and_finish() {
        let game = tempfile::tempdir().unwrap();
        fs::write(
            game.path().join("horizon-export.txt"),
            "encoder=/bin/false\n",
        )
        .unwrap();
        let config = EncoderConfig::load(game.path(), false).unwrap();
        let folder = ExportFolder::create(game.path(), "write").unwrap();
        let size = [1024, 1024];
        let mut pipe = EncoderPipe::spawn(&folder, &config, size, (60, 1)).unwrap();
        let err = pipe.write(0, size, &vec![0; 1024 * 1024 * 3]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        assert!(err.to_string().contains("exit status: 1"), "{err}");

        let folder = ExportFolder::create(game.path(), "finish").unwrap();
        let pipe = EncoderPipe::spawn(&folder, &config, size, (60, 1)).unwrap();
        let err = Writer::encoder(pipe).unwrap().finish().unwrap_err();
        assert!(err.to_string().contains("exit status: 1"), "{err}");
    }

    #[test]
    fn slow_encoder_applies_backpressure_and_receives_frames_in_order() {
        let game = tempfile::tempdir().unwrap();
        let script = game.path().join("test-encoder");
        // The gate keeps the pipe full until the submitter has filled two queue slots.
        fs::write(
            &script,
            r#"#!/bin/sh
printf '%s\n' "$@" >&2
while [ ! -f read-now ]; do sleep .01; done
cat > video.mkv
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            game.path().join("horizon-export.txt"),
            "encoder=test-encoder\nencoder_args=-metadata 'title=one take'\ncontainer=mkv\n",
        )
        .unwrap();
        let config = EncoderConfig::load(game.path(), false).unwrap();
        let folder = ExportFolder::create(game.path(), "take").unwrap();
        let size = [1024, 1024];
        let frame_bytes = 1024 * 1024 * 3;
        let pipe = EncoderPipe::spawn(&folder, &config, size, (30_000, 1001)).unwrap();
        let writer = Writer::encoder(pipe).unwrap();
        let (progress, submitted) = channel();
        let worker = thread::spawn(move || {
            for index in 0..4 {
                writer.write(index, size, vec![index as u8; frame_bytes])?;
                let _ = progress.send(index);
            }
            writer.finish()
        });

        let first_three = [
            submitted.recv_timeout(Duration::from_secs(5)),
            submitted.recv_timeout(Duration::from_secs(5)),
            submitted.recv_timeout(Duration::from_secs(5)),
        ];
        let fourth = submitted.recv_timeout(Duration::from_millis(100));
        // Release the child before asserting so a failing test also cleans up.
        fs::write(folder.path().join("read-now"), []).unwrap();
        assert_eq!(worker.join().unwrap().unwrap(), 4 * frame_bytes as u64);
        assert_eq!(first_three, [Ok(0), Ok(1), Ok(2)]);
        assert_eq!(fourth, Err(RecvTimeoutError::Timeout));
        let video = fs::read(folder.path().join("video.mkv")).unwrap();
        assert_eq!(video.len(), 4 * frame_bytes);
        for (index, frame) in video.chunks_exact(frame_bytes).enumerate() {
            assert!(frame.iter().all(|pixel| *pixel == index as u8));
        }
        assert_eq!(
            fs::read_to_string(folder.path().join("encoder.log")).unwrap(),
            "-f\nrawvideo\n-pix_fmt\nrgb24\n-s\n1024x1024\n-r\n30000/1001\n-i\n-\n-an\n-metadata\ntitle=one take\nvideo.mkv\n"
        );
    }
}
