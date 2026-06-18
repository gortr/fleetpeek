use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use x11rb::{
    connection::Connection,
    image::Image,
    protocol::xproto::{ConnectionExt, Visualtype, Window},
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
}

#[derive(Debug)]
pub struct X11PreviewCapture {
    conn: RustConnection,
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
        Ok(Self { conn })
    }

    pub fn capture(&self, request: PreviewCaptureRequest) -> Result<PreviewFrame> {
        let started = Instant::now();
        let geometry = self
            .conn
            .get_geometry(request.xid)?
            .reply()
            .context("failed to read preview window geometry")?;
        if geometry.width == 0 || geometry.height == 0 {
            return Err(anyhow!("preview window has empty geometry"));
        }

        let (image, visual_id) = Image::get(
            &self.conn,
            request.xid,
            0,
            0,
            geometry.width,
            geometry.height,
        )
        .context("failed to capture X11 window image")?;
        let visual = find_visual(&self.conn, visual_id)
            .ok_or_else(|| anyhow!("capture visual {visual_id} was not found"))?;
        let (target_width, target_height) = fit_dimensions(
            geometry.width,
            geometry.height,
            request.target_width.max(1),
            request.target_height.max(1),
        );
        let rgba = scale_image_to_rgba(&image, visual, target_width, target_height);

        Ok(PreviewFrame {
            layout_key: request.layout_key,
            width: target_width,
            height: target_height,
            rgba,
            capture_duration: started.elapsed(),
            source_pixels: u64::from(geometry.width) * u64::from(geometry.height),
        })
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
}
