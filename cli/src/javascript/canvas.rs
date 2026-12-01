//! Drawing surfaces for `<canvas>` 2D contexts. Scripts build paths in
//! device space (the adapter applies the transform) and Rust fills and
//! strokes them with tiny-skia, inside the renderer sandbox.

use apollo_engine::layout::assets::Bitmap;
use resvg::tiny_skia::{
    self, BlendMode, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};
use std::{collections::HashMap, fmt::Write};

/// Size limits per canvas and per page.
const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_PIXELS: u64 = 8 * 1024 * 1024;
const MAX_CANVASES: usize = 32;
/// Path commands accepted in one draw call.
const MAX_PATH: usize = 1 << 20;

#[derive(Default)]
pub(super) struct Surfaces {
    surfaces: HashMap<u32, Surface>,
}

struct Surface {
    pixmap: Pixmap,
    dirty: bool,
}

impl Surfaces {
    fn pixels(&self, except: u32) -> u64 {
        self.surfaces
            .iter()
            .filter(|(handle, _)| **handle != except)
            .map(|(_, surface)| {
                u64::from(surface.pixmap.width()) * u64::from(surface.pixmap.height())
            })
            .sum()
    }

    /// Creates or resizes the surface of `handle`, clearing it.
    pub fn resize(&mut self, handle: u32, width: u32, height: u32) -> bool {
        let (width, height) = (width.clamp(1, MAX_SIDE), height.clamp(1, MAX_SIDE));
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_PIXELS
            || self.pixels(handle) + pixels > MAX_TOTAL_PIXELS
            || (!self.surfaces.contains_key(&handle) && self.surfaces.len() >= MAX_CANVASES)
        {
            return false;
        }
        let Some(pixmap) = Pixmap::new(width, height) else {
            return false;
        };
        self.surfaces.insert(
            handle,
            Surface {
                pixmap,
                dirty: true,
            },
        );
        true
    }

    /// Fills (mode 0), strokes (1) or clears (2) a path. `path` holds
    /// commands: 0 move x y, 1 line x y, 2 quad x1 y1 x y, 3 cubic
    /// x1 y1 x2 y2 x y, 4 close. `style` is red, green, blue, alpha (0..1),
    /// line width, cap, join and the even-odd flag.
    pub fn draw(&mut self, handle: u32, mode: u32, path: &[f64], style: &[f64]) -> bool {
        let Some(surface) = self.surfaces.get_mut(&handle) else {
            return false;
        };
        if path.len() > MAX_PATH || style.len() < 8 {
            return false;
        }
        let Some(path) = build(path) else {
            return true;
        };
        let channel = |value: f64| value.clamp(0.0, 255.0).round() as u8;
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color_rgba8(
            channel(style[0]),
            channel(style[1]),
            channel(style[2]),
            channel(style[3] * 255.0),
        );
        if mode == 2 {
            paint.blend_mode = BlendMode::Clear;
        }
        let rule = if style[7] != 0.0 {
            FillRule::EvenOdd
        } else {
            FillRule::Winding
        };
        match mode {
            0 | 2 => surface
                .pixmap
                .fill_path(&path, &paint, rule, Transform::identity(), None),
            1 => {
                let stroke = Stroke {
                    width: (style[4] as f32).clamp(0.0, 1024.0),
                    line_cap: match style[5] as u32 {
                        1 => LineCap::Round,
                        2 => LineCap::Square,
                        _ => LineCap::Butt,
                    },
                    line_join: match style[6] as u32 {
                        1 => LineJoin::Round,
                        2 => LineJoin::Bevel,
                        _ => LineJoin::Miter,
                    },
                    ..Stroke::default()
                };
                surface
                    .pixmap
                    .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            _ => return false,
        }
        surface.dirty = true;
        true
    }

    /// Straight-alpha RGBA of a rectangle, as hex, for `getImageData`.
    /// Pixels outside the surface read as transparent.
    pub fn read(&self, handle: u32, x: i32, y: i32, width: u32, height: u32) -> Option<String> {
        let surface = self.surfaces.get(&handle)?;
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return None;
        }
        let mut output = String::with_capacity(width as usize * height as usize * 8);
        for row in 0..i64::from(height) {
            for column in 0..i64::from(width) {
                let (px, py) = (i64::from(x) + column, i64::from(y) + row);
                let pixel = u32::try_from(px)
                    .ok()
                    .zip(u32::try_from(py).ok())
                    .and_then(|(px, py)| surface.pixmap.pixel(px, py))
                    .map(|pixel| pixel.demultiply());
                let bytes = pixel.map_or([0; 4], |p| [p.red(), p.green(), p.blue(), p.alpha()]);
                for byte in bytes {
                    let _ = write!(output, "{byte:02x}");
                }
            }
        }
        Some(output)
    }

    /// `putImageData`: writes straight-alpha RGBA hex at `x`, `y`.
    pub fn write(&mut self, handle: u32, hex: &str, x: i32, y: i32, width: u32) -> bool {
        let Some(surface) = self.surfaces.get_mut(&handle) else {
            return false;
        };
        if width == 0 || !hex.len().is_multiple_of(8) || hex.len() / 8 > MAX_PIXELS as usize {
            return false;
        }
        let (canvas_width, canvas_height) = (
            surface.pixmap.width() as i32,
            surface.pixmap.height() as i32,
        );
        let data = surface.pixmap.pixels_mut();
        for (index, chunk) in hex.as_bytes().chunks(8).enumerate() {
            let (column, row) = ((index as u32 % width) as i32, (index as u32 / width) as i32);
            let (px, py) = (x + column, y + row);
            if px < 0 || py < 0 || px >= canvas_width || py >= canvas_height {
                continue;
            }
            let byte = |offset: usize| {
                std::str::from_utf8(&chunk[offset..offset + 2])
                    .ok()
                    .and_then(|text| u8::from_str_radix(text, 16).ok())
                    .unwrap_or(0)
            };
            let color = tiny_skia::ColorU8::from_rgba(byte(0), byte(2), byte(4), byte(6));
            data[(py * canvas_width + px) as usize] = color.premultiply();
        }
        surface.dirty = true;
        true
    }

    /// The surface as a PNG, for `toDataURL` and `toBlob`.
    pub fn png(&self, handle: u32) -> Option<Vec<u8>> {
        let surface = self.surfaces.get(&handle)?;
        let rgba = straight(&surface.pixmap);
        let mut bytes = Vec::new();
        let mut encoder =
            png::Encoder::new(&mut bytes, surface.pixmap.width(), surface.pixmap.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().ok()?.write_image_data(&rgba).ok()?;
        Some(bytes)
    }

    /// Bitmaps of the surfaces drawn since the last call, scaled to the
    /// page image limits.
    pub fn take_dirty(&mut self) -> Vec<(u32, Bitmap)> {
        let mut output = Vec::new();
        for (handle, surface) in &mut self.surfaces {
            if !surface.dirty {
                continue;
            }
            surface.dirty = false;
            let rgba = straight(&surface.pixmap);
            output.push((
                *handle,
                crate::subresources::shrink(
                    surface.pixmap.width() as usize,
                    surface.pixmap.height() as usize,
                    &rgba,
                ),
            ));
        }
        output
    }
}

fn straight(pixmap: &Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect()
}

fn build(commands: &[f64]) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    let mut index = 0;
    let number = |index: usize| {
        commands
            .get(index)
            .map(|value| *value as f32)
            .filter(|value| value.is_finite())
    };
    while index < commands.len() {
        match commands[index] as u32 {
            0 => {
                builder.move_to(number(index + 1)?, number(index + 2)?);
                index += 3;
            }
            1 => {
                builder.line_to(number(index + 1)?, number(index + 2)?);
                index += 3;
            }
            2 => {
                builder.quad_to(
                    number(index + 1)?,
                    number(index + 2)?,
                    number(index + 3)?,
                    number(index + 4)?,
                );
                index += 5;
            }
            3 => {
                builder.cubic_to(
                    number(index + 1)?,
                    number(index + 2)?,
                    number(index + 3)?,
                    number(index + 4)?,
                    number(index + 5)?,
                    number(index + 6)?,
                );
                index += 7;
            }
            4 => {
                builder.close();
                index += 1;
            }
            _ => return None,
        }
    }
    builder.finish()
}
