use crate::network::Blocked;
use apollo_engine::layout::assets::{
    self as engine_assets, Assets, Bitmap, CssImage, MAX_HIDDEN, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE,
    MAX_IMAGES, MAX_RESOURCES, MAX_TOTAL_IMAGE_BYTES, Resource, ResourceKind,
};
use apollo_engine::{Node, layout::svg};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::{Cursor, Read},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

pub const MAX_WIRE: u64 = 48 * 1024 * 1024;
const MAX_CSS: usize = 512 * 1024;
/// Bytes per external script and for all scripts of one document.
pub const MAX_SCRIPT: usize = 4 * 1024 * 1024;
pub const SCRIPT_BUDGET: usize = 16 * 1024 * 1024;
/// Compressed bytes per image and for all subresources of one document.
const MAX_IMAGE: usize = 512 * 1024;
const BATCH_BUDGET: usize = 12 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub struct RenderInput {
    pub html: String,
    pub fetched: Vec<Fetched>,
    pub script_base: Option<String>,
    /// Element-hiding selectors chosen by the shield for this page.
    #[serde(default)]
    pub hidden: Vec<String>,
}

impl RenderInput {
    pub fn new(html: String) -> Self {
        Self {
            html,
            fetched: Vec::new(),
            script_base: None,
            hidden: Vec::new(),
        }
    }
    pub fn estimated_bytes(&self) -> u64 {
        (self.html.capacity()
            + self
                .fetched
                .iter()
                .map(|item| item.body.capacity() + item.resource.href.capacity())
                .sum::<usize>()) as u64
    }
}

#[derive(Serialize, Deserialize)]
pub struct Fetched {
    pub resource: Resource,
    #[serde(with = "apollo_engine::layout::assets::base64_bytes")]
    pub body: Vec<u8>,
}

/// Concurrent connections for one document's subresources.
const WORKERS: usize = 16;

/// Fetches the references a document declared, a few at a time, under one
/// shared deadline and byte budget. With `protect`, the shield skips ads and
/// trackers before any connection and counts them. Results keep document
/// order, so earlier images win when the decoded-image budget runs out.
pub fn fetch(
    session: &crate::network::Session,
    base: &Url,
    references: Vec<Resource>,
    protect: bool,
) -> (Vec<Fetched>, Blocked) {
    struct Queue {
        pending: VecDeque<(usize, Resource, Url)>,
        other_budget: usize,
        other_in_flight: usize,
        script_budget: usize,
        script_in_flight: usize,
    }

    let mut blocked = Blocked::default();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut pending = VecDeque::new();
    for (index, resource) in references.into_iter().take(MAX_RESOURCES).enumerate() {
        let Ok(url) = session.mode().subresource(base, &resource.href) else {
            continue;
        };
        if protect && let Some(category) = session.blocked(base, &url, resource.kind) {
            blocked.add(category);
            continue;
        }
        pending.push_back((index, resource, url));
    }
    let workers = WORKERS.min(pending.len());
    // Scripts draw on their own budget, so large bundles reserved in flight do
    // not crowd out images and CSS. When a budget is temporarily tied up in
    // flight, workers pick another kind or wait for unused bytes to come back
    // instead of dropping later scripts.
    let queue = Mutex::new(Queue {
        pending,
        other_budget: BATCH_BUDGET,
        other_in_flight: 0,
        script_budget: SCRIPT_BUDGET,
        script_in_flight: 0,
    });
    let notify = Condvar::new();
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let (index, resource, url, limit) = {
                        let Ok(mut state) = queue.lock() else {
                            return;
                        };
                        loop {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() || state.pending.is_empty() {
                                return;
                            }
                            let ready = state.pending.iter().position(|(_, res, _)| {
                                if res.kind == ResourceKind::Script {
                                    state.script_budget > 0
                                } else {
                                    state.other_budget > 0
                                }
                            });
                            if let Some(position) = ready {
                                let (index, resource, url) =
                                    state.pending.remove(position).expect("queued job");
                                let limit = if resource.kind == ResourceKind::Script {
                                    let limit = state.script_budget.min(MAX_SCRIPT);
                                    state.script_budget -= limit;
                                    state.script_in_flight += 1;
                                    limit
                                } else {
                                    let cap = match resource.kind {
                                        ResourceKind::Css => MAX_CSS,
                                        ResourceKind::Image => MAX_IMAGE,
                                        ResourceKind::Script => unreachable!(),
                                    };
                                    let limit = state.other_budget.min(cap);
                                    state.other_budget -= limit;
                                    state.other_in_flight += 1;
                                    limit
                                };
                                break (index, resource, url, limit);
                            }
                            let wait_script = state.script_in_flight > 0
                                && state
                                    .pending
                                    .iter()
                                    .any(|(_, res, _)| res.kind == ResourceKind::Script);
                            let wait_other = state.other_in_flight > 0
                                && state
                                    .pending
                                    .iter()
                                    .any(|(_, res, _)| res.kind != ResourceKind::Script);
                            if !wait_script && !wait_other {
                                return;
                            }
                            let Ok((guard, _)) = notify.wait_timeout(state, remaining) else {
                                return;
                            };
                            state = guard;
                        }
                    };
                    let body = session
                        .resource(base, url, resource.kind, deadline, limit, protect)
                        .ok();
                    let unused = limit - body.as_ref().map_or(0, Vec::len);
                    if let Ok(mut state) = queue.lock() {
                        if resource.kind == ResourceKind::Script {
                            state.script_budget += unused;
                            state.script_in_flight -= 1;
                        } else {
                            state.other_budget += unused;
                            state.other_in_flight -= 1;
                        }
                        notify.notify_all();
                    }
                    if let (Some(body), Ok(mut results)) = (body, results.lock()) {
                        results.push((index, Fetched { resource, body }));
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_default();
    results.sort_unstable_by_key(|(index, _)| *index);
    let fetched = results.into_iter().map(|(_, item)| item).collect();
    (fetched, blocked)
}

pub fn fetch_module_graph(
    session: &crate::network::Session,
    renderer: &crate::worker::Renderer,
    base: &Url,
    input: &mut RenderInput,
) {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut seen = std::collections::HashSet::new();
    let mut budget = SCRIPT_BUDGET;
    for item in input
        .fetched
        .iter()
        .filter(|item| item.resource.kind == ResourceKind::Script)
    {
        if let Ok(url) = session.mode().subresource(base, &item.resource.href) {
            seen.insert(url.to_string());
        }
        budget = budget.saturating_sub(item.body.len());
    }
    for _ in 0..MAX_RESOURCES {
        if Instant::now() >= deadline || seen.len() >= MAX_RESOURCES || budget == 0 {
            break;
        }
        let Ok(missing) = renderer.missing_modules(input) else {
            break;
        };
        let mut progress = false;
        for href in missing {
            if seen.len() == MAX_RESOURCES || budget == 0 || Instant::now() >= deadline {
                break;
            }
            let Ok(url) = session.mode().subresource(base, &href) else {
                continue;
            };
            let href = url.to_string();
            if !seen.insert(href.clone()) {
                continue;
            }
            if let Ok(body) = session.resource(
                base,
                url,
                ResourceKind::Script,
                deadline,
                budget.min(MAX_SCRIPT),
                true,
            ) {
                budget -= body.len();
                input.fetched.push(Fetched {
                    resource: Resource {
                        kind: ResourceKind::Script,
                        href,
                    },
                    body,
                });
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }
}

pub fn decode(resources: Vec<Fetched>, hidden: Vec<String>, nodes: &[Node]) -> Assets {
    let mut assets = Assets {
        hidden: hidden
            .into_iter()
            .take(MAX_HIDDEN)
            .filter(|selector| selector.len() <= 256)
            .collect(),
        ..Assets::default()
    };
    let mut decoded = 0;
    // Inline SVGs come first: they are logos and icons in the page header,
    // cheap to draw, and would otherwise lose the budget to photos further
    // down. They get at most a quarter of it, at twice their CSS size so
    // icons stay sharp when a stylesheet enlarges them.
    // Images decode on a few threads; the budgets then apply in document
    // order, so the result matches decoding them one by one.
    let inline: Vec<_> = svg::collect(nodes).into_iter().take(MAX_IMAGES).collect();
    let vectors = in_parallel(&inline, |inline| {
        vector(inline.markup.as_bytes(), 2.0).map(|(bitmap, ..)| bitmap)
    });
    for (inline, bitmap) in inline.into_iter().zip(vectors) {
        if let Some(bitmap) = bitmap
            && decoded + bitmap.rgba.len() <= MAX_TOTAL_IMAGE_BYTES / 4
        {
            decoded += bitmap.rgba.len();
            assets.image_keys.insert(inline.key, assets.images.len());
            assets.images.push(bitmap);
        }
    }
    let resources: Vec<Fetched> = resources.into_iter().take(MAX_RESOURCES).collect();
    let bitmaps = in_parallel(&resources, |item| {
        (item.resource.kind == ResourceKind::Image && item.body.len() <= MAX_IMAGE)
            .then(|| image(&item.body, MAX_TOTAL_IMAGE_BYTES))
            .flatten()
    });
    for (item, bitmap) in resources.into_iter().zip(bitmaps) {
        match item.resource.kind {
            ResourceKind::Css if item.body.len() <= MAX_CSS => {
                if let Ok(css) = String::from_utf8(item.body) {
                    assets.styles.insert(item.resource.href, css);
                }
            }
            ResourceKind::Image => {
                if let Some(bitmap) = bitmap
                    && decoded + bitmap.rgba.len() <= MAX_TOTAL_IMAGE_BYTES
                    && assets.images.len() < MAX_IMAGES
                {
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
    css_images(&mut assets, nodes);
    assets
}

/// Threads that decode images at once. Each may hold a full source image
/// (up to 32 MB) while it scales it down, so the count stays small.
const DECODE_THREADS: usize = 4;

/// Maps `items` on up to `DECODE_THREADS` threads, keeping their order.
fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(DECODE_THREADS)
        .min(items.len());
    if threads <= 1 {
        return items.iter().map(&work).collect();
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    let result = work(item);
                    if let Ok(mut results) = results.lock() {
                        results.push((index, result));
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_default();
    if results.len() != items.len() {
        // A thread failed: do the work here rather than lose items.
        return items.iter().map(&work).collect();
    }
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

/// Decodes the `data:` images that stylesheets name in `background-image`
/// and `mask`, such as menu arrows and other icons. Runs again when scripts
/// add styles; URLs already tried are skipped. Returns whether any was added.
pub fn css_images(assets: &mut Assets, nodes: &[Node]) -> bool {
    let inline = engine_assets::inline_css(nodes);
    let mut urls = Vec::new();
    for css in assets.styles.values().map(String::as_str).chain(inline) {
        engine_assets::css_data_images(css, &mut urls);
    }
    // Icons get a budget of their own, so photos decoded first cannot
    // crowd them out.
    let mut decoded: usize = assets
        .css_images
        .values()
        .filter_map(|image| assets.images.get(image.bitmap))
        .map(|bitmap| bitmap.rgba.len())
        .sum();
    let mut added = false;
    for url in urls {
        let key = engine_assets::css_image_key(url);
        if assets.images.len() >= engine_assets::MAX_PAGE_IMAGES
            || assets.css_tried.len() >= engine_assets::MAX_CSS_IMAGES
        {
            break;
        }
        if !assets.css_tried.insert(key) {
            continue;
        }
        let Some((bitmap, width, height)) = data_url(url).and_then(|body| {
            css_image(
                &body,
                engine_assets::MAX_CSS_IMAGE_BYTES.saturating_sub(decoded),
            )
        }) else {
            continue;
        };
        decoded += bitmap.rgba.len();
        assets.css_images.insert(
            key,
            CssImage {
                bitmap: assets.images.len(),
                width,
                height,
            },
        );
        assets.images.push(bitmap);
        added = true;
    }
    added
}

/// The bytes of a `data:` URL, base64 or percent-encoded.
fn data_url(url: &str) -> Option<Vec<u8>> {
    use base64::{
        Engine, alphabet,
        engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    };
    let (meta, payload) = url.get(5..)?.split_once(',')?;
    if meta
        .rsplit(';')
        .next()
        .is_some_and(|last| last.trim().eq_ignore_ascii_case("base64"))
    {
        let lenient = GeneralPurpose::new(
            &alphabet::STANDARD,
            GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
        );
        let mut compact = percent_decode(payload.as_bytes());
        compact.retain(|byte| !byte.is_ascii_whitespace());
        return lenient.decode(compact).ok();
    }
    Some(percent_decode(payload.as_bytes()))
}

fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        let byte = input[index];
        let hex = |offset: usize| {
            input
                .get(index + offset)
                .and_then(|digit| (*digit as char).to_digit(16))
        };
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(1), hex(2))
        {
            output.push((high * 16 + low) as u8);
            index += 3;
        } else {
            // CSS escapes a quote or newline inside url() with a backslash.
            if byte != b'\\' {
                output.push(byte);
            }
            index += 1;
        }
    }
    output
}

/// Decodes an image named by CSS and gives its size in CSS pixels. SVGs
/// are rasterized at twice that size so icons stay sharp.
fn css_image(body: &[u8], remaining: usize) -> Option<(Bitmap, i32, i32)> {
    if is_svg(body) {
        let (bitmap, width, height) = vector(body, 2.0)?;
        return (bitmap.rgba.len() <= remaining).then_some((bitmap, width, height));
    }
    let bitmap = image(body, remaining)?;
    let (width, height) = (bitmap.width as i32, bitmap.height as i32);
    Some((bitmap, width, height))
}

/// Adds an image or stylesheet that a script requested after the page
/// loaded, under the key the page used, within the page budgets.
pub fn add(assets: &mut Assets, kind: ResourceKind, key: String, body: Vec<u8>) -> bool {
    match kind {
        ResourceKind::Css if body.len() <= MAX_CSS && assets.styles.len() < MAX_RESOURCES * 2 => {
            match String::from_utf8(body) {
                Ok(css) => {
                    assets.styles.insert(key, css);
                    true
                }
                Err(_) => false,
            }
        }
        ResourceKind::Image if body.len() <= MAX_IMAGE && assets.images.len() < MAX_IMAGES => {
            if assets.image_keys.contains_key(&key) {
                return true;
            }
            let decoded: usize = assets.images.iter().map(|bitmap| bitmap.rgba.len()).sum();
            match image(&body, MAX_TOTAL_IMAGE_BYTES.saturating_sub(decoded)) {
                Some(bitmap) => {
                    assets.image_keys.insert(key, assets.images.len());
                    assets.images.push(bitmap);
                    true
                }
                None => false,
            }
        }
        _ => false,
    }
}

/// Largest source image the sandbox decodes, before scaling it down.
const MAX_SOURCE_SIDE: usize = 4096;
const MAX_SOURCE_PIXELS: usize = 8 * 1024 * 1024;

/// Decodes a PNG or JPEG, chosen by its signature rather than the declared
/// MIME type, and scales it down to the display budget.
fn image(body: &[u8], remaining: usize) -> Option<Bitmap> {
    let (width, height, rgba) = if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(body)?
    } else if body.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg(body)?
    } else if is_svg(body) {
        let (bitmap, ..) = vector(body, 1.0)?;
        return (bitmap.rgba.len() <= remaining).then_some(bitmap);
    } else {
        return None;
    };
    let bitmap = shrink(width, height, &rgba);
    (bitmap.valid() && bitmap.rgba.len() <= remaining).then_some(bitmap)
}

/// SVG files start with markup; the `<svg` tag sits within the prologue.
fn is_svg(body: &[u8]) -> bool {
    let head = &body[..body.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    text.starts_with('<') && text.contains("<svg")
}

/// Rasterizes SVG markup with resvg, at `scale` times its own size and within
/// the per-image budget. External references never load: `<image>` hrefs
/// resolve to nothing, so a page cannot make the renderer read local files.
fn vector(markup: &[u8], scale: f32) -> Option<(Bitmap, i32, i32)> {
    use resvg::{tiny_skia, usvg};
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        max_depth: 32,
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(markup, &options).ok()?;
    let size = tree.size();
    let side = MAX_IMAGE_SIDE as f32;
    let scale = scale
        .min(side / size.width())
        .min(side / size.height())
        .min((MAX_IMAGE_PIXELS as f32 / (size.width() * size.height())).sqrt());
    let width = (size.width() * scale).round().clamp(1.0, side) as u32;
    let height = (size.height() * scale).round().clamp(1.0, side) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(
            width as f32 / size.width(),
            height as f32 / size.height(),
        ),
        &mut pixmap.as_mut(),
    );
    // tiny-skia stores premultiplied alpha; bitmaps use straight alpha.
    let mut rgba = pixmap.take();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = (u16::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    let bitmap = Bitmap {
        width,
        height,
        rgba,
    };
    let css = |side: f32| (side.round() as i32).clamp(1, 4096);
    bitmap
        .valid()
        .then_some((bitmap, css(size.width()), css(size.height())))
}

fn source_fits(width: usize, height: usize) -> bool {
    (1..=MAX_SOURCE_SIDE).contains(&width)
        && (1..=MAX_SOURCE_SIDE).contains(&height)
        && width * height <= MAX_SOURCE_PIXELS
}

fn png(body: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(body),
        png::Limits {
            bytes: MAX_SOURCE_PIXELS * 4,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width as usize, reader.info().height as usize);
    if !source_fits(width, height) {
        return None;
    }
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let output = reader.next_frame(&mut bytes).ok()?;
    if output.width as usize != width || output.height as usize != height {
        return None;
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in bytes[..output.buffer_size()].chunks_exact(output.color_type.samples()) {
        rgba.extend_from_slice(&match pixel {
            [g] => [*g, *g, *g, 255],
            [g, a] => [*g, *g, *g, *a],
            [r, g, b] => [*r, *g, *b, 255],
            [r, g, b, a] => [*r, *g, *b, *a],
            _ => return None,
        });
    }
    Some((width, height, rgba))
}

fn jpeg(body: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{colorspace::ColorSpace, options::DecoderOptions},
    };
    let options = DecoderOptions::default()
        .set_max_width(MAX_SOURCE_SIDE)
        .set_max_height(MAX_SOURCE_SIDE)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(body), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    if !source_fits(width, height) {
        return None;
    }
    let rgba = decoder.decode().ok()?;
    (rgba.len() == width * height * 4).then_some((width, height, rgba))
}

/// Averages pixel blocks so the bitmap fits the per-image budget. Pages keep
/// images at display size instead of the camera resolution the server sent.
pub(crate) fn shrink(width: usize, height: usize, rgba: &[u8]) -> Bitmap {
    let side = MAX_IMAGE_SIDE as usize;
    let mut scale = (side as f64 / width as f64).min(side as f64 / height as f64);
    scale = scale.min((MAX_IMAGE_PIXELS as f64 / (width * height) as f64).sqrt());
    if scale >= 1.0 {
        return Bitmap {
            width: width as u32,
            height: height as u32,
            rgba: rgba.to_vec(),
        };
    }
    let target_width = ((width as f64 * scale) as usize).max(1);
    let target_height = ((height as f64 * scale) as usize).max(1);
    let mut output = Vec::with_capacity(target_width * target_height * 4);
    for y in 0..target_height {
        let (top, bottom) = (
            y * height / target_height,
            ((y + 1) * height / target_height).max(y * height / target_height + 1),
        );
        for x in 0..target_width {
            let (left, right) = (
                x * width / target_width,
                ((x + 1) * width / target_width).max(x * width / target_width + 1),
            );
            let mut sum = [0u32; 4];
            for row in top..bottom {
                for pixel in rgba[(row * width + left) * 4..(row * width + right) * 4]
                    .as_chunks::<4>()
                    .0
                {
                    for (total, value) in sum.iter_mut().zip(pixel) {
                        *total += u32::from(*value);
                    }
                }
            }
            let count = ((bottom - top) * (right - left)) as u32;
            output.extend(sum.map(|total| (total / count) as u8));
        }
    }
    Bitmap {
        width: target_width as u32,
        height: target_height as u32,
        rgba: output,
    }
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
    fn decodes_css_data_images_once() {
        assert_eq!(data_url("data:text/plain,a%20b").unwrap(), b"a b");
        assert_eq!(data_url("data:image/png;base64,AQID").unwrap(), [1, 2, 3]);
        // Padding is optional in data URLs.
        assert_eq!(data_url("data:;base64,AQI").unwrap(), [1, 2]);
        assert!(data_url("data:nothing").is_none());

        let svg = "data:image/svg+xml;charset=utf8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20viewBox%3D%220%200%2024%2024%22%3E%3Cpath%20d%3D%22M0%200h24v24H0z%22%2F%3E%3C%2Fsvg%3E";
        let nodes = apollo_engine::parse(&format!(
            "<style>.a{{mask:url({svg})}}</style><i style=\"background:url('{svg}')\"></i>"
        ))
        .unwrap();
        let mut assets = Assets::default();
        assert!(css_images(&mut assets, &nodes));
        let image = assets.css_images[&engine_assets::css_image_key(svg)];
        assert_eq!((image.width, image.height), (24, 24));
        assert_eq!(assets.images[image.bitmap].width, 48);
        assert_eq!(assets.images.len(), 1);
        // Already tried: nothing new on the next layout.
        assert!(!css_images(&mut assets, &nodes));
    }

    #[test]
    fn decodes_png_with_alpha_and_respects_total_pixel_budget() {
        let bytes = sample();
        let bitmap = image(&bytes, 8).unwrap();
        assert_eq!(bitmap.width, 2);
        assert_eq!(bitmap.rgba, [1, 2, 3, 255, 5, 6, 7, 128]);
        assert!(image(&bytes, 7).is_none());
        assert!(image(b"invalid image", MAX_TOTAL_IMAGE_BYTES).is_none());
    }

    #[test]
    fn rasterizes_svg_files_and_inline_svgs_without_loading_files() {
        let file = br#"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
        let bitmap = image(file, MAX_TOTAL_IMAGE_BYTES).unwrap();
        assert_eq!((bitmap.width, bitmap.height), (20, 10));
        assert_eq!(&bitmap.rgba[(5 * 20 + 5) * 4..][..4], &[255, 0, 0, 255]);
        assert_eq!(bitmap.rgba[(5 * 20 + 15) * 4 + 3], 0);

        // An <image> pointing at a local file must render nothing.
        let local = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="/etc/hostname" width="4" height="4"/></svg>"#;
        let blank = image(local, MAX_TOTAL_IMAGE_BYTES).unwrap();
        assert!(blank.rgba.iter().all(|&value| value == 0));

        let nodes = apollo_engine::parse(
            r#"<p><svg viewBox="0 0 8 8"><circle cx="4" cy="4" r="4" fill="blue"/></svg></p>"#,
        )
        .unwrap();
        let assets = decode(Vec::new(), Vec::new(), &nodes);
        let bitmap = &assets.images[0];
        assert_eq!((bitmap.width, bitmap.height), (16, 16));
        assert_eq!(&bitmap.rgba[(8 * 16 + 8) * 4..][..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn decodes_jpeg_by_signature_and_scales_large_images_down() {
        let bytes = include_bytes!("../../fixtures/amostra.jpg");
        let bitmap = image(bytes, MAX_TOTAL_IMAGE_BYTES).unwrap();
        assert_eq!((bitmap.width, bitmap.height), (40, 20));
        // The fixture is red on the left half and blue on the right half.
        let left = &bitmap.rgba[(10 * 40 + 5) * 4..][..4];
        let right = &bitmap.rgba[(10 * 40 + 35) * 4..][..4];
        assert!(left[0] > 200 && left[2] < 60, "{left:?}");
        assert!(right[2] > 200 && right[0] < 60, "{right:?}");

        let large = shrink(2000, 1000, &vec![128; 2000 * 1000 * 4]);
        assert!(large.valid());
        assert!(large.width as usize * large.height as usize <= MAX_IMAGE_PIXELS);
        assert_eq!(large.width / large.height, 2);
        assert!(large.rgba.iter().all(|&value| value == 128));
    }

    #[test]
    fn concurrent_script_fetches_wait_for_in_flight_budget_instead_of_dropping() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::{Ipv4Addr, TcpListener},
            thread,
        };
        const COUNT: usize = 8;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = crate::network::Mode::Loopback
            .parse(&format!("http://{}/", listener.local_addr().unwrap()))
            .unwrap();
        let server = thread::spawn(move || {
            for _ in 0..COUNT {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                        break;
                    }
                }
                let body = format!("/*{path}*/");
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let session = crate::network::Session::new(None, 0, 0).unwrap();
        let refs: Vec<Resource> = (0..COUNT)
            .map(|i| Resource {
                kind: ResourceKind::Script,
                href: format!("/chunk-{i}.js"),
            })
            .collect();
        let (fetched, _) = fetch(&session, &base, refs, true);
        server.join().unwrap();
        assert_eq!(fetched.len(), COUNT);
        for (i, item) in fetched.iter().enumerate() {
            assert_eq!(item.resource.href, format!("/chunk-{i}.js"));
        }
    }
}
