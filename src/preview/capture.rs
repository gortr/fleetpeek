use std::{
    collections::BTreeMap,
    ptr::null_mut,
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context, Result};
use rustix::mm::{mmap, munmap, MapFlags, ProtFlags};
use x11rb::{
    connection::Connection,
    image::Image,
    protocol::{
        composite::{ConnectionExt as CompositeConnectionExt, Redirect},
        damage::{ConnectionExt as DamageConnectionExt, ReportLevel},
        shm::ConnectionExt as ShmConnectionExt,
        xproto::{self, ConnectionExt, ImageFormat, Visualtype, Window},
        Event,
    },
    rust_connection::RustConnection,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CaptureCapabilities {
    pub mit_shm: bool,
    pub composite: bool,
    pub damage: bool,
}

#[derive(Clone, Debug)]
pub struct PreviewCaptureRequest {
    pub layout_key: String,
    pub xid: Window,
    pub target_width: u16,
    pub target_height: u16,
}

#[derive(Clone, Debug)]
pub struct PreviewFrame {
    pub layout_key: String,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
    pub capture_duration: Duration,
    pub source_pixels: u64,
    pub capture_path: &'static str,
}

#[derive(Debug)]
pub struct X11PreviewCapture {
    conn: RustConnection,
    targets: BTreeMap<Window, CaptureTarget>,
    use_composite: bool,
    use_damage: bool,
    use_shm: bool,
}

#[derive(Clone, Copy, Debug)]
struct CaptureTarget {
    pixmap: u32,
    damage: Option<u32>,
    width: u16,
    height: u16,
    dirty: bool,
}

impl CaptureCapabilities {
    pub fn probe() -> Result<Self> {
        let (conn, _) =
            RustConnection::connect(None).context("failed to connect to X11 for capture probe")?;

        Ok(Self {
            mit_shm: extension_present(&conn, b"MIT-SHM")?,
            composite: extension_present(&conn, b"Composite")?,
            damage: extension_present(&conn, b"DAMAGE")?,
        })
    }

    pub fn preferred_path_available(self) -> bool {
        self.mit_shm && self.composite && self.damage
    }
}

impl X11PreviewCapture {
    pub fn connect() -> Result<Self> {
        let (conn, _) = RustConnection::connect(None)
            .context("failed to connect to X11 for preview capture")?;
        let capabilities = CaptureCapabilities {
            mit_shm: extension_present(&conn, b"MIT-SHM")?,
            composite: extension_present(&conn, b"Composite")?,
            damage: extension_present(&conn, b"DAMAGE")?,
        };
        let use_shm = capabilities.mit_shm
            && conn
                .shm_query_version()
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|version| {
                    version.major_version > 1
                        || (version.major_version == 1 && version.minor_version >= 2)
                });

        Ok(Self {
            conn,
            targets: BTreeMap::new(),
            use_composite: capabilities.composite,
            use_damage: capabilities.composite && capabilities.damage,
            use_shm,
        })
    }

    pub fn capture(&mut self, request: PreviewCaptureRequest) -> Result<Option<PreviewFrame>> {
        let started = Instant::now();
        self.drain_damage_events()?;
        let geometry = self
            .conn
            .get_geometry(request.xid)?
            .reply()
            .context("failed to read preview window geometry")?;
        if geometry.width == 0 || geometry.height == 0 {
            return Err(anyhow!("preview window has empty geometry"));
        }

        let drawable = self.capture_drawable(request.xid, geometry.width, geometry.height);
        if self.use_damage
            && self
                .targets
                .get(&request.xid)
                .is_some_and(|target| !target.dirty)
        {
            return Ok(None);
        }

        let (image, visual_id, used_shm) = if self.use_shm {
            match self.capture_shm(drawable, geometry.width, geometry.height) {
                Ok((image, visual)) => (image, visual, true),
                Err(error) => {
                    tracing::debug!(?error, "MIT-SHM capture failed; using core fallback");
                    let (image, visual) =
                        Image::get(&self.conn, drawable, 0, 0, geometry.width, geometry.height)
                            .context("failed to capture X11 window image")?;
                    (image, visual, false)
                }
            }
        } else {
            let (image, visual) =
                Image::get(&self.conn, drawable, 0, 0, geometry.width, geometry.height)
                    .context("failed to capture X11 window image")?;
            (image, visual, false)
        };
        let visual = find_visual(&self.conn, visual_id)
            .ok_or_else(|| anyhow!("capture visual {visual_id} was not found"))?;
        let (target_width, target_height) = fit_dimensions(
            geometry.width,
            geometry.height,
            request.target_width.max(1),
            request.target_height.max(1),
        );
        let rgba = scale_image_to_rgba(&image, visual, target_width, target_height);
        if is_blank_frame(&rgba) {
            return Err(anyhow!("captured preview frame was completely black"));
        }

        if let Some(target) = self.targets.get_mut(&request.xid) {
            target.dirty = false;
            if let Some(damage) = target.damage {
                let _ = self.conn.damage_subtract(damage, 0_u32, 0_u32);
            }
        }

        Ok(Some(PreviewFrame {
            layout_key: request.layout_key,
            width: target_width,
            height: target_height,
            rgba,
            capture_duration: started.elapsed(),
            source_pixels: u64::from(geometry.width) * u64::from(geometry.height),
            capture_path: match (used_shm, drawable != request.xid) {
                (true, true) => "MIT-SHM + Composite/DAMAGE",
                (true, false) => "MIT-SHM window fallback",
                (false, true) => "Core X11 + Composite/DAMAGE",
                (false, false) => "Core X11 window fallback",
            },
        }))
    }

    fn capture_drawable(&mut self, xid: Window, width: u16, height: u16) -> u32 {
        if !self.use_composite {
            return xid;
        }

        let stale = self
            .targets
            .get(&xid)
            .is_some_and(|target| target.width != width || target.height != height);
        if stale {
            self.remove_target(xid);
        }
        if let Some(target) = self.targets.get(&xid) {
            return target.pixmap;
        }

        match self.create_target(xid, width, height) {
            Ok(pixmap) => pixmap,
            Err(error) => {
                tracing::debug!(?error, xid, "Composite capture unavailable; using window");
                self.use_composite = false;
                self.use_damage = false;
                xid
            }
        }
    }

    fn create_target(&mut self, xid: Window, width: u16, height: u16) -> Result<u32> {
        self.conn
            .composite_redirect_window(xid, Redirect::AUTOMATIC)?
            .check()?;
        let pixmap = self.conn.generate_id()?;
        self.conn
            .composite_name_window_pixmap(xid, pixmap)?
            .check()?;
        let damage = if self.use_damage {
            let damage = self.conn.generate_id()?;
            self.conn
                .damage_create(damage, pixmap, ReportLevel::NON_EMPTY)?
                .check()?;
            Some(damage)
        } else {
            None
        };
        self.conn.flush()?;
        self.targets.insert(
            xid,
            CaptureTarget {
                pixmap,
                damage,
                width,
                height,
                dirty: true,
            },
        );
        Ok(pixmap)
    }

    fn drain_damage_events(&mut self) -> Result<()> {
        while let Some(event) = self.conn.poll_for_event()? {
            if let Event::DamageNotify(event) = event {
                if let Some(target) = self
                    .targets
                    .values_mut()
                    .find(|target| target.damage == Some(event.damage))
                {
                    target.dirty = true;
                }
            }
        }
        Ok(())
    }

    fn capture_shm(&self, drawable: u32, width: u16, height: u16) -> Result<(Image<'static>, u32)> {
        let allocation = usize::from(width)
            .checked_mul(usize::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| anyhow!("preview shared-memory size overflow"))?;
        let shmseg = self.conn.generate_id()?;
        let segment = self
            .conn
            .shm_create_segment(shmseg, allocation.try_into()?, false)?
            .reply()
            .context("failed to create MIT-SHM segment")?;
        let address = unsafe {
            mmap(
                null_mut(),
                allocation,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                &segment.shm_fd,
                0,
            )?
        };

        let reply = self
            .conn
            .shm_get_image(
                drawable,
                0,
                0,
                width,
                height,
                !0,
                u8::from(ImageFormat::Z_PIXMAP),
                shmseg,
                0,
            )?
            .reply();
        let result = reply.and_then(|reply| {
            let size = usize::try_from(reply.size).map_err(|_| {
                x11rb::errors::ReplyError::ConnectionError(
                    x11rb::errors::ConnectionError::ParseError(
                        x11rb::errors::ParseError::InvalidValue,
                    ),
                )
            })?;
            if size > allocation {
                return Err(x11rb::errors::ReplyError::ConnectionError(
                    x11rb::errors::ConnectionError::InsufficientMemory,
                ));
            }
            let data = unsafe { std::slice::from_raw_parts(address.cast::<u8>(), size) }.to_vec();
            Ok((reply, data))
        });
        let _ = self.conn.shm_detach(shmseg);
        let _ = unsafe { munmap(address, allocation) };
        let (reply, data) = result.context("MIT-SHM image request failed")?;
        let visual = reply.visual;
        let image = Image::get_from_reply(
            self.conn.setup(),
            width,
            height,
            xproto::GetImageReply {
                depth: reply.depth,
                sequence: reply.sequence,
                visual,
                data,
            },
        )
        .context("failed to decode MIT-SHM image")?;
        Ok((image, visual))
    }

    fn remove_target(&mut self, xid: Window) {
        if let Some(target) = self.targets.remove(&xid) {
            if let Some(damage) = target.damage {
                let _ = self.conn.damage_destroy(damage);
            }
            let _ = self.conn.free_pixmap(target.pixmap);
            let _ = self
                .conn
                .composite_unredirect_window(xid, Redirect::AUTOMATIC);
        }
    }
}

impl Drop for X11PreviewCapture {
    fn drop(&mut self) {
        for xid in self.targets.keys().copied().collect::<Vec<_>>() {
            self.remove_target(xid);
        }
        let _ = self.conn.flush();
    }
}

fn extension_present(conn: &RustConnection, name: &[u8]) -> Result<bool> {
    Ok(conn
        .query_extension(name)?
        .reply()
        .context("failed to query X11 extension")?
        .present)
}

fn find_visual(conn: &RustConnection, visual_id: u32) -> Option<&Visualtype> {
    conn.setup()
        .roots
        .iter()
        .flat_map(|screen| &screen.allowed_depths)
        .flat_map(|depth| &depth.visuals)
        .find(|visual| visual.visual_id == visual_id)
}

fn scale_image_to_rgba(
    image: &Image<'_>,
    visual: &Visualtype,
    target_width: u16,
    target_height: u16,
) -> Vec<u8> {
    let mut rgba = vec![0; usize::from(target_width) * usize::from(target_height) * 4];

    for target_y in 0..target_height {
        let source_y =
            (u32::from(target_y) * u32::from(image.height()) / u32::from(target_height)) as u16;
        for target_x in 0..target_width {
            let source_x =
                (u32::from(target_x) * u32::from(image.width()) / u32::from(target_width)) as u16;
            let pixel = image.get_pixel(source_x, source_y);
            let offset =
                (usize::from(target_y) * usize::from(target_width) + usize::from(target_x)) * 4;
            rgba[offset] = extract_channel(pixel, visual.red_mask);
            rgba[offset + 1] = extract_channel(pixel, visual.green_mask);
            rgba[offset + 2] = extract_channel(pixel, visual.blue_mask);
            rgba[offset + 3] = 255;
        }
    }

    rgba
}

fn extract_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }

    let shift = mask.trailing_zeros();
    let value = (pixel & mask) >> shift;
    let maximum = mask >> shift;
    ((value * 255 + maximum / 2) / maximum) as u8
}

fn is_blank_frame(rgba: &[u8]) -> bool {
    !rgba.is_empty()
        && rgba
            .chunks_exact(4)
            .all(|pixel| pixel[0] == 0 && pixel[1] == 0 && pixel[2] == 0)
}

fn fit_dimensions(
    source_width: u16,
    source_height: u16,
    max_width: u16,
    max_height: u16,
) -> (u16, u16) {
    let width_scale = f64::from(max_width) / f64::from(source_width);
    let height_scale = f64::from(max_height) / f64::from(source_height);
    let scale = width_scale.min(height_scale).min(1.0);

    (
        (f64::from(source_width) * scale).round().max(1.0) as u16,
        (f64::from(source_height) * scale).round().max(1.0) as u16,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_path_requires_all_extensions() {
        assert!(CaptureCapabilities {
            mit_shm: true,
            composite: true,
            damage: true,
        }
        .preferred_path_available());

        assert!(!CaptureCapabilities {
            mit_shm: true,
            composite: true,
            damage: false,
        }
        .preferred_path_available());
    }

    #[test]
    fn extracts_scaled_color_channels() {
        assert_eq!(extract_channel(0x00ff_0000, 0x00ff_0000), 255);
        assert_eq!(extract_channel(0x0000_7f00, 0x0000_ff00), 127);
        assert_eq!(extract_channel(0, 0), 0);
    }

    #[test]
    fn fits_capture_dimensions_without_distortion() {
        assert_eq!(fit_dimensions(1920, 1080, 240, 120), (213, 120));
        assert_eq!(fit_dimensions(800, 600, 400, 400), (400, 300));
    }

    #[test]
    fn detects_completely_black_frames_only() {
        assert!(is_blank_frame(&[0, 0, 0, 255, 0, 0, 0, 255]));
        assert!(!is_blank_frame(&[0, 0, 0, 255, 1, 0, 0, 255]));
        assert!(!is_blank_frame(&[]));
    }
}
