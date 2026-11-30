use apollo_engine::layout::assets::{
    Assets, Bitmap, MAX_IMAGE_PIXELS, MAX_RESOURCES, MAX_TOTAL_IMAGE_BYTES, Resource, ResourceKind,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    io::{Cursor, Read},
    time::{Duration, Instant},
};

pub const MAX_WIRE: u64 = 26 * 1024 * 1024;
const MAX_CSS: usize = 128 * 1024;
const MAX_PNG: usize = 256 * 1024;
const BATCH_BUDGET: usize = 768 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct RenderInput {
    pub html: String,
    pub fetched: Vec<Fetched>,
    pub clicks: Option<Vec<String>>,
}

impl RenderInput {
    pub fn new(html: String) -> Self {
        Self {
            html,
            fetched: Vec::new(),
            clicks: None,
        }
    }
    pub fn estimated_bytes(&self) -> u64 {
        (self.html.capacity()
            + self
                .clicks
                .iter()
                .flatten()
                .map(String::capacity)
                .sum::<usize>()
            + self
                .fetched
                .iter()
                .map(|item| item.body.capacity() + item.resource.href.capacity())
                .sum::<usize>()) as u64
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Fetched {
    pub resource: Resource,
    pub body: Vec<u8>,
}

pub fn fetch(
    session: &crate::network::Session,
    base: &Url,
    references: Vec<Resource>,
) -> Vec<Fetched> {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut budget = BATCH_BUDGET;
    let mut fetched = Vec::new();
    for resource in references.into_iter().take(MAX_RESOURCES) {
        let limit = budget.min(match resource.kind {
            ResourceKind::Css => MAX_CSS,
            ResourceKind::Png => MAX_PNG,
        });
        if deadline <= Instant::now() || limit == 0 {
            break;
        }
        if let Ok(url) = session.mode().resolve(base, &resource.href)
            && let Ok(body) = session.resource(base, url, resource.kind, deadline, limit)
        {
            budget -= body.len();
            fetched.push(Fetched { resource, body });
        }
    }
    fetched
}

pub fn decode(resources: Vec<Fetched>) -> Assets {
    let mut assets = Assets::default();
    let mut decoded = 0;
    for item in resources.into_iter().take(MAX_RESOURCES) {
        match item.resource.kind {
            ResourceKind::Css if item.body.len() <= MAX_CSS => {
                if let Ok(css) = String::from_utf8(item.body) {
                    assets.styles.insert(item.resource.href, css);
                }
            }
            ResourceKind::Png if item.body.len() <= MAX_PNG => {
                if let Some(bitmap) = png(&item.body, MAX_TOTAL_IMAGE_BYTES - decoded) {
                    decoded += bitmap.rgba.len();
                    assets
                        .image_keys
                        .insert(item.resource.href, assets.images.len());
                    assets.images.push(bitmap);
                }
            }
            _ => {}
        }
    }
    assets
}

fn png(body: &[u8], remaining: usize) -> Option<Bitmap> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(body),
        png::Limits {
            bytes: 4 * 1024 * 1024,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return None;
    }
    let pixels = width as usize * height as usize;
    if pixels > MAX_IMAGE_PIXELS || pixels * 4 > remaining {
        return None;
    }
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let output = reader.next_frame(&mut bytes).ok()?;
    if output.width != width || output.height != height {
        return None;
    }
    let mut rgba = Vec::with_capacity(pixels * 4);
    for pixel in bytes[..output.buffer_size()].chunks_exact(output.color_type.samples()) {
        rgba.extend_from_slice(&match pixel {
            [g] => [*g, *g, *g, 255],
            [g, a] => [*g, *g, *g, *a],
            [r, g, b] => [*r, *g, *b, 255],
            [r, g, b, a] => [*r, *g, *b, *a],
            _ => return None,
        });
    }
    let bitmap = Bitmap {
        width,
        height,
        rgba,
    };
    bitmap.valid().then_some(bitmap)
}

pub fn read_wire() -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_WIRE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_WIRE {
        return Err("Pedido IPC acima do limite.".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[1, 2, 3, 255, 5, 6, 7, 128])
            .unwrap();
        bytes
    }

    #[test]
    fn decodes_png_with_alpha_and_respects_total_pixel_budget() {
        let bytes = sample();
        let bitmap = png(&bytes, 8).unwrap();
        assert_eq!(bitmap.width, 2);
        assert_eq!(bitmap.rgba, [1, 2, 3, 255, 5, 6, 7, 128]);
        assert!(png(&bytes, 7).is_none());
        assert!(png(b"invalid image", MAX_TOTAL_IMAGE_BYTES).is_none());
    }
}
