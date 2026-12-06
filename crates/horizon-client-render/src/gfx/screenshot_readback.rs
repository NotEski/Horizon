//! Screenshot GPU waits happen on a worker; the owning thread receives mutable pixels.
use super::screenshot::{HdrScreenshot, PendingScreenshot};
use super::{Result, ScreenshotRequest, hdr10_to_rgb16, padded_row, square_downscale};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct Reader {
    pub device: wgpu::Device,
    pub config: wgpu::SurfaceConfiguration,
}
impl Reader {
    /// The pixels `copy_frame` read back into `buffer`, 4 bytes each, row after row.
    fn read_frame(&self, buffer: &wgpu::Buffer) -> Result<Vec<[u8; 4]>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = sender.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| e.to_string())?;
        receiver
            .recv()
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let (width, height, row) = (
            self.config.width as usize,
            self.config.height as usize,
            padded_row(self.config.width) as usize,
        );
        let mut pixels = Vec::with_capacity(width * height);
        {
            let data = buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
            for y in 0..height {
                pixels.extend_from_slice(data[y * row..y * row + width * 4].as_chunks::<4>().0);
            }
        }
        buffer.unmap();
        Ok(pixels)
    }
    pub(super) fn read_screenshot(
        &self,
        request: &ScreenshotRequest,
        buffer: &wgpu::Buffer,
        hdr_buffer: Option<&wgpu::Buffer>,
    ) -> Result<PendingScreenshot> {
        let bgra = matches!(
            self.config.format.remove_srgb_suffix(),
            wgpu::TextureFormat::Bgra8Unorm
        );
        let mut pixels = Vec::with_capacity((self.config.width * self.config.height * 4) as usize);
        for px in self.read_frame(buffer)? {
            let (r, b) = if bgra { (px[2], px[0]) } else { (px[0], px[2]) };
            pixels.extend_from_slice(&[r, px[1], b, 255]);
        }
        // NativeImage.resizeSubRectTo on takeAutoScreenshot's grab: the icon
        // is the frame's centre square averaged down to its size.
        let (width, height, pixels) = match request.size {
            Some(size) => (
                size[0],
                size[1],
                square_downscale(&pixels, self.config.width, self.config.height, size),
            ),
            None => (self.config.width, self.config.height, pixels),
        };
        let hdr = hdr_buffer.and_then(|buffer| match self.read_frame(buffer) {
            Ok(pixels) => Some(HdrScreenshot {
                size: [self.config.width, self.config.height],
                pixels: hdr10_to_rgb16(&pixels),
            }),
            Err(e) => {
                log::warn!("Horizon renderer: HDR screenshot readback: {e}");
                None
            }
        });
        Ok(PendingScreenshot {
            path: request.path.clone(),
            background: request.background,
            no_replace: false,
            image: mod_api::ScreenshotImage::new(width, height, pixels),
            hdr,
        })
    }
}

type Outcome = std::result::Result<PendingScreenshot, String>;

#[derive(Default)]
pub(super) struct Readbacks(
    Vec<Receiver<Outcome>>,
    #[cfg(test)] Vec<std::thread::JoinHandle<()>>,
);
impl Readbacks {
    /// No readback is running or waiting to be polled.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn start(
        &mut self,
        reader: Reader,
        request: ScreenshotRequest,
        buffer: wgpu::Buffer,
        hdr: Option<wgpu::Buffer>,
    ) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("Screenshot readback".into())
            .spawn(move || {
                let result = reader
                    .read_screenshot(&request, &buffer, hdr.as_ref())
                    .map_err(|e| e.to_string());
                let _ = sender.send(result);
            })?;
        #[cfg(test)]
        self.1.push(worker);
        #[cfg(not(test))]
        drop(worker);
        self.0.push(receiver);
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Outcome> {
        let outcome = match self.0.first()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("screenshot readback worker stopped".into()),
        };
        self.0.remove(0);
        Some(outcome)
    }
}

#[cfg(test)]
impl Drop for Readbacks {
    fn drop(&mut self) {
        self.0.clear();
        let mut panic = None;
        for worker in self.1.drain(..) {
            if let Err(error) = worker.join() {
                panic.get_or_insert(error);
            }
        }
        if !std::thread::panicking()
            && let Some(error) = panic
        {
            std::panic::resume_unwind(error);
        }
    }
}

#[cfg(test)]
mod tests {}
