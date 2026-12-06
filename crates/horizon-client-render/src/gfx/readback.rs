//! Screenshots of a swapchain that cannot be copied from. OpenGL's surfaces
//! offer `RENDER_ATTACHMENT` only, so a frame whose pixels are read back
//! (the screenshot key, a world's icon) is drawn into a texture that can be,
//! then drawn onto the swapchain image as a fullscreen triangle. A float frame
//! (`Renderer::frame_format`) with HDR output off goes the same way every frame.

/// The texture a frame to read back is drawn into, and the pass that puts it
/// on the swapchain afterwards.
#[derive(Default)]
pub struct Readback {
    texture: Option<wgpu::Texture>,
    /// The 8-bit texture `finish` put the frame on, where the swapchain image can't be read
    /// back; `present` then draws it instead of `texture`.
    finished: Option<wgpu::Texture>,
    blitter: Option<(wgpu::TextureFormat, wgpu::util::TextureBlitter)>,
    /// A frame drew into `texture` (or `finished`) and still has to reach the swapchain.
    drawn: bool,
}

/// A swapchain image (or the offscreen target) a frame is drawn for: its size, format and usage.
#[derive(Clone, Copy)]
pub struct Image {
    pub size: wgpu::Extent3d,
    pub format: wgpu::TextureFormat,
    pub usage: wgpu::TextureUsages,
}

impl Image {
    fn of(texture: &wgpu::Texture) -> Self {
        Self {
            size: texture.size(),
            format: texture.format(),
            usage: texture.usage(),
        }
    }
}

/// Whether a frame in `format` drawn for `image` needs a texture of its own (`Readback::target`).
fn needed(image: Image, format: wgpu::TextureFormat, screenshot: bool) -> bool {
    format != image.format.remove_srgb_suffix()
        || (screenshot && !image.usage.contains(wgpu::TextureUsages::COPY_SRC))
}

/// The texture a frame in `format` for `image` is drawn into.
fn texture(device: &wgpu::Device, image: Image, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Horizon screenshot frame"),
        size: image.size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

impl Readback {
    /// The texture this frame draws into instead of the swapchain image
    /// `surface`, in the frame's `format`: `None` unless that differs from the
    /// swapchain's, or the frame is read back (`screenshot`) and the image
    /// cannot be copied from.
    pub fn target(
        &mut self,
        device: &wgpu::Device,
        surface: &wgpu::Texture,
        format: wgpu::TextureFormat,
        screenshot: bool,
    ) -> Option<wgpu::Texture> {
        let image = Image::of(surface);
        if !needed(image, format, screenshot) {
            // A frame given up after `target` (#13624) left `drawn` set, and `present` would
            // draw its stale texture over this one.
            self.drawn = false;
            return None;
        }
        if !self.fits(image, format) {
            self.texture = Some(texture(device, image, format));
        }
        self.drawn = true;
        self.texture.clone()
    }

    /// Makes `target`'s texture where a frame for `image` needs one it lacks, the old one let go
    /// first: `false` where there was no room for it (#13624), and nothing is kept then. Called
    /// before the swapchain image is taken, so the frame can be skipped and tried again on the
    /// next without holding one.
    pub fn ready(
        &mut self,
        device: &wgpu::Device,
        image: Image,
        format: wgpu::TextureFormat,
        screenshot: bool,
    ) -> bool {
        if !needed(image, format, screenshot) || self.fits(image, format) {
            return true;
        }
        self.texture = None;
        self.texture =
            super::frame_targets::made(device, super::frame_targets::Kind::Readback, || {
                texture(device, image, format)
            });
        self.texture.is_some()
    }

    /// Whether `texture` is there at `image`'s size in `format`.
    fn fits(&self, image: Image, format: wgpu::TextureFormat) -> bool {
        self.texture
            .as_ref()
            .is_some_and(|t| t.size() == image.size && t.format() == format)
    }

    /// The frame `target` gave, finished onto 8 bits of the swapchain image `surface`'s format,
    /// clipped and rounded as an 8-bit frame holds it, for what draws over it from here on
    /// (`Renderer::overlay_format`): `surface` itself, or, for a screenshot it can't be copied
    /// from, a texture of its own that `present` then draws there.
    pub fn finish(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        surface: &wgpu::Texture,
        screenshot: bool,
    ) -> Option<wgpu::Texture> {
        let frame = self.texture.clone().filter(|_| self.drawn)?;
        let format = surface.format().remove_srgb_suffix();
        let target = if !screenshot || surface.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            self.drawn = false;
            surface.clone()
        } else {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Horizon finished frame"),
                size: frame.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            self.finished = Some(texture.clone());
            texture
        };
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        });
        self.blit(device, encoder, &frame, &view, format);
        Some(target)
    }

    /// Draws the frame `target` (or `finish`) gave onto the swapchain image `surface`; nothing
    /// when this frame drew straight into it.
    pub fn present(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        surface: &wgpu::Texture,
    ) {
        let finished = self.finished.take();
        if !std::mem::take(&mut self.drawn) {
            return;
        }
        let Some(texture) = finished.or_else(|| self.texture.clone()) else {
            return;
        };
        self.draw_onto(device, encoder, &texture, surface);
    }

    /// Draws `frame` onto the swapchain image (or offscreen target) `surface`.
    pub fn draw_onto(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        surface: &wgpu::Texture,
    ) {
        // The frame's passes write the swapchain through its non-sRGB view
        // (`view_formats`), so the copy goes there unconverted too.
        let format = surface.format().remove_srgb_suffix();
        let target = surface.create_view(&wgpu::TextureViewDescriptor {
            format: Some(format),
            ..Default::default()
        });
        self.blit(device, encoder, frame, &target, format);
    }

    /// `frame` (a float frame) in an 8-bit texture of `format`, clamped to 0..1
    /// as an 8-bit frame holds it, for a screenshot to read back.
    pub fn unorm_copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        let copy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Horizon screenshot copy"),
            size: frame.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target = copy.create_view(&Default::default());
        self.blit(device, encoder, frame, &target, format);
        copy
    }

    fn blit(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        if self.blitter.as_ref().is_none_or(|b| b.0 != format) {
            self.blitter = Some((format, wgpu::util::TextureBlitter::new(device, format)));
        }
        let source = source.create_view(&Default::default());
        if let Some((_, blitter)) = &self.blitter {
            blitter.copy(device, encoder, &source, target);
        }
    }
}

#[cfg(test)]
mod tests {}
