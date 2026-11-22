//! An offscreen capture queues copies in submission order. The GPU and writer
//! can each hold a few frames while the render thread prepares the next one.

use super::{GpuChecks, Renderer, Result, copy_frame_into, drawable_size, padded_row};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wgpu::TextureFormat;

const SLOTS: usize = 3;
// The encoder's own stalled-write limit is 60 s. A receiver abandoned without
// being dropped must also eventually release a session that is being closed.
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(65);

pub struct ExportFrame {
    pub index: u32,
    pub size: [u32; 2],
    pub rgb: Vec<u8>,
}

struct Copy {
    index: u32,
    buffer: wgpu::Buffer,
    submission: wgpu::SubmissionIndex,
    bgra: bool,
}

pub(super) struct Readbacks {
    original_size: [u32; 2],
    size: [u32; 2],
    available: Receiver<wgpu::Buffer>,
    armed: Option<(u32, wgpu::Buffer)>,
    reserved: Option<wgpu::Buffer>,
    bgra: bool,
    copies: Option<SyncSender<Copy>>,
    recycle: SyncSender<Vec<u8>>,
    closing: Arc<AtomicBool>,
    worker: Option<JoinHandle<std::result::Result<(), String>>>,
}

impl Readbacks {
    fn new(
        device: &wgpu::Device,
        original_size: [u32; 2],
        size: [u32; 2],
        out: SyncSender<ExportFrame>,
    ) -> Result<Self> {
        let bytes = u64::from(padded_row(size[0])) * u64::from(size[1]);
        if bytes > device.limits().max_buffer_size {
            return Err("export readback exceeds the device's buffer limit".into());
        }
        let (return_buffer, available) = sync_channel(SLOTS);
        let checks = GpuChecks::push(device);
        for _ in 0..SLOTS {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Horizon export readback"),
                size: bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            return_buffer.try_send(buffer).expect("new export pool");
        }
        if let Some(error) = checks.pop() {
            return Err(format!("could not allocate export readbacks: {error}").into());
        }

        let (copies, ready) = sync_channel::<Copy>(SLOTS);
        let (recycle, recycled) = sync_channel::<Vec<u8>>(SLOTS);
        let closing = Arc::new(AtomicBool::new(false));
        let finish = Arc::clone(&closing);
        let device = device.clone();
        let worker = thread::Builder::new()
            .name("frame-readback".into())
            .spawn(move || {
                for copy in ready {
                    let slice = copy.buffer.slice(..);
                    let (mapped, result) = sync_channel(1);
                    slice.map_async(wgpu::MapMode::Read, move |status| {
                        let _ = mapped.try_send(status);
                    });
                    device
                        .poll(wgpu::PollType::Wait {
                            submission_index: Some(copy.submission),
                            timeout: Some(Duration::from_secs(10)),
                        })
                        .map_err(|e| e.to_string())?;
                    result
                        .recv_timeout(Duration::from_secs(10))
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())?;
                    let mut rgb = recycled.try_recv().unwrap_or_default();
                    {
                        let mapped = slice.get_mapped_range().map_err(|e| e.to_string())?;
                        unpack_rgb(&mapped, size, copy.bgra, &mut rgb);
                    }
                    copy.buffer.unmap();
                    send_frame(
                        &out,
                        &finish,
                        ExportFrame {
                            index: copy.index,
                            size,
                            rgb,
                        },
                    )?;
                    let _ = return_buffer.try_send(copy.buffer);
                }
                Ok(())
            })?;
        Ok(Self {
            original_size,
            size,
            available,
            armed: None,
            reserved: None,
            bgra: false,
            copies: Some(copies),
            recycle,
            closing,
            worker: Some(worker),
        })
    }

    fn arm(&mut self, index: u32) -> Result<()> {
        if let Some((armed, _)) = &self.armed {
            return if *armed == index {
                Ok(())
            } else {
                Err("another export frame is already armed".into())
            };
        }
        let buffer = match self.reserved.take() {
            Some(buffer) => buffer,
            None => self.available.recv()?,
        };
        self.armed = Some((index, buffer));
        Ok(())
    }

    pub(super) fn armed(&self) -> bool {
        self.armed.is_some()
    }

    pub(super) fn copy(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) -> Result<()> {
        self.bgra = rgb_order(texture.format()).ok_or("unsupported SDR capture format")?;
        let size = texture.size();
        if [size.width, size.height] != self.size {
            return Err("export capture source changed size".into());
        }
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return Err("export has no readable SDR capture source".into());
        }
        let (_, buffer) = self.armed.as_ref().expect("armed export copy");
        copy_frame_into(encoder, texture, buffer, self.size);
        Ok(())
    }

    pub(super) fn submitted(&mut self, submission: wgpu::SubmissionIndex) -> Result<()> {
        let (index, buffer) = self.armed.take().expect("submitted export copy");
        self.copies.as_ref().unwrap().send(Copy {
            index,
            buffer,
            submission,
            bgra: self.bgra,
        })?;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.closing.store(true, Ordering::Release);
        self.copies.take();
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            worker
                .join()
                .map_err(|_| "export readback worker panicked")??;
        }
        Ok(())
    }
}

impl Drop for Readbacks {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn send_frame(
    out: &SyncSender<ExportFrame>,
    closing: &AtomicBool,
    mut frame: ExportFrame,
) -> std::result::Result<(), String> {
    let mut deadline = None;
    loop {
        match out.try_send(frame) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Disconnected(_)) => return Err("export receiver disconnected".into()),
            Err(TrySendError::Full(pending)) => frame = pending,
        }
        if closing.load(Ordering::Acquire)
            && Instant::now() >= *deadline.get_or_insert_with(|| Instant::now() + OUTPUT_TIMEOUT)
        {
            return Err("export receiver stalled while draining readbacks".into());
        }
        thread::park_timeout(Duration::from_millis(2));
    }
}

fn rgb_order(format: TextureFormat) -> Option<bool> {
    match format.remove_srgb_suffix() {
        TextureFormat::Bgra8Unorm => Some(true),
        TextureFormat::Rgba8Unorm => Some(false),
        _ => None,
    }
}

fn unpack_rgb(mapped: &[u8], [width, height]: [u32; 2], bgra: bool, rgb: &mut Vec<u8>) {
    rgb.clear();
    rgb.reserve(width as usize * height as usize * 3);
    let (red, blue) = if bgra { (2, 0) } else { (0, 2) };
    for row in mapped.chunks_exact(padded_row(width) as usize) {
        for p in row[..width as usize * 4].as_chunks::<4>().0 {
            rgb.extend_from_slice(&[p[red], p[1], p[blue]]);
        }
    }
}

impl Renderer {
    pub fn export_adapter_name(&self) -> String {
        self.adapter.get_info().name
    }

    pub fn begin_frame_export(
        &mut self,
        size: [u32; 2],
        out: SyncSender<ExportFrame>,
    ) -> Result<()> {
        if self.frame_export.is_some() || self.surface.is_some() || self.offscreen.is_none() {
            return Err("frame export needs an idle offscreen renderer".into());
        }
        if rgb_order(self.config.format).is_none() {
            return Err("frame export needs an 8-bit RGBA or BGRA target".into());
        }
        if !drawable_size(
            size[0],
            size[1],
            self.device.limits().max_texture_dimension_2d,
        ) {
            return Err("invalid export target size".into());
        }
        let original = [self.config.width, self.config.height];
        let readbacks = Readbacks::new(&self.device, original, size, out)?;
        self.land_frame();
        self.frame_gen.stop();
        let checks = GpuChecks::push(&self.device);
        self.resize(size[0], size[1]);
        let error = checks.pop();
        if error.is_some() || self.depth.is_none() {
            self.resize(original[0], original[1]);
            return Err("could not allocate the export color and depth targets".into());
        }
        self.world_post.forget_history();
        self.reset_shader_pack_history();
        self.frame_export = Some(readbacks);
        Ok(())
    }

    /// Waits for an available staging buffer before arming the copy.
    pub fn arm_export_frame(&mut self, index: u32) -> Result<()> {
        self.frame_export
            .as_mut()
            .ok_or("no frame export")?
            .arm(index)
    }

    /// Return a slot if the attempted draw left its armed copy unsubmitted.
    pub fn disarm_export_frame(&mut self) -> bool {
        if let Some(export) = &mut self.frame_export
            && let Some((_, buffer)) = export.armed.take()
        {
            export.reserved = Some(buffer);
            true
        } else {
            false
        }
    }

    pub fn frame_export_failed(&self) -> bool {
        self.frame_export
            .as_ref()
            .and_then(|r| r.worker.as_ref())
            .is_some_and(|w| w.is_finished())
    }

    pub fn frame_export_recycler(&self) -> Option<SyncSender<Vec<u8>>> {
        self.frame_export
            .as_ref()
            .map(|export| export.recycle.clone())
    }

    pub fn end_frame_export(&mut self) -> Result<()> {
        let Some(mut readbacks) = self.frame_export.take() else {
            return Ok(());
        };
        let outcome = readbacks.finish();
        let [width, height] = readbacks.original_size;
        self.land_frame();
        if self.device_lost() {
            self.config.width = width;
            self.config.height = height;
            return outcome;
        }
        self.resize(width, height);
        self.world_post.forget_history();
        self.reset_shader_pack_history();
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "daily"]
    fn portrait_readbacks_keep_frame_order_rows_and_rgb_channels() {
        let _gpu = super::super::test_gpu::lock();
        let Some(adapter) = super::super::test_gpu::adapter() else {
            return;
        };
        let (device, queue) = super::super::test_gpu::device(&adapter);
        let [width, height] = [1080, 1920];
        assert_eq!(padded_row(width), 4352);
        let colors: [[u8; 3]; 7] = [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [0, 255, 255],
            [255, 255, 0],
            [255, 0, 255],
            [255, 255, 255],
        ];
        for format in [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm] {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let (out, frames) = sync_channel(1);
            let mut readbacks = Readbacks::new(&device, [640, 480], [width, height], out).unwrap();
            let recycle = readbacks.recycle.clone();
            let consume = thread::spawn(move || {
                let mut order = Vec::new();
                for frame in frames {
                    assert_eq!(frame.size, [width, height]);
                    assert_eq!(frame.rgb.len(), (width * height * 3) as usize);
                    let expected = colors[frame.index as usize];
                    assert!(frame.rgb.as_chunks::<3>().0.iter().all(|p| *p == expected));
                    order.push(frame.index);
                    let _ = recycle.try_send(frame.rgb);
                }
                order
            });
            for (index, rgb) in colors.into_iter().enumerate() {
                let [r, g, b] = rgb.map(|c| f64::from(c) / 255.0);
                readbacks.arm(index as u32).unwrap();
                let view = texture.create_view(&Default::default());
                let mut encoder = device.create_command_encoder(&Default::default());
                drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                }));
                readbacks.copy(&mut encoder, &texture).unwrap();
                readbacks
                    .submitted(queue.submit([encoder.finish()]))
                    .unwrap();
            }
            readbacks.finish().unwrap();
            assert_eq!(consume.join().unwrap(), [0, 1, 2, 3, 4, 5, 6]);
        }
    }
}
