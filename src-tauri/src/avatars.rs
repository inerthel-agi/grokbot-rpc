//! Bot avatars drawn like in Grok Bot: the shape's face from Grok Bot's own tray
//! pictures, painted in the bot's colour, with the eye holes filled in. The
//! pictures are read from the installed app, so none of its artwork ships here.
//! A custom image comes from the copy Grok Bot keeps after downloading it.

use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Side of one frame of the `@2x` face strips, in pixels.
pub(crate) const SIZE: usize = 36;
/// The most front-facing frame of the face animation: both eyes show on every shape.
const FRONT_FRAME: usize = 11;
const ASSETS: &str = "dist/electron-main/menubar-tray/assets";
/// Side of a custom image once shrunk: twice the list's 26 px, for high-DPI screens.
pub(crate) const PHOTO_SIZE: usize = 52;

/// The avatar as `SIZE`×`SIZE` RGBA pixels, or None when Grok Bot has no picture for the shape.
pub(crate) fn avatar_rgba(shape: &str, color: [u8; 3]) -> Option<Vec<u8>> {
    Some(paint(&front_alpha(strips().get(shape)?)?, color))
}

/// Grok Bot's avatar palette.
pub(crate) fn avatar_rgb(name: &str) -> [u8; 3] {
    let rgb: u32 = match name {
        // Grok Bot's black is #000, which would vanish on the dark themes.
        "black" => 0x2a2a2a,
        "brown" => 0x936439,
        "red" => 0xff263c,
        "orange" => 0xff6700,
        "yellow" => 0xff9800,
        "lemon" => 0xffd400,
        "green" => 0x00c972,
        "cyan" => 0x00bca6,
        "blue" => 0x1084fe,
        "violet" => 0x9159fe,
        "magenta" => 0xff309b,
        _ => 0x777777,
    };
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

/// Where Grok Bot keeps a bot's custom image (`avatarPhoto.key`) once downloaded.
pub(crate) fn photo_path(key: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(dir)
            .join("Grok Bot")
            .join("roster-avatars")
            .join(key),
    )
}

/// The custom image as `size`×`size` RGBA pixels, or None while Grok Bot has no
/// copy of it or the copy is not a PNG. Only these decoded pixels ever leave the
/// file: whatever else it holds is never shown or uploaded.
pub(crate) fn photo_rgba(key: &str, size: usize) -> Option<Vec<u8>> {
    read_photo(&photo_path(key)?, size)
}

fn read_photo(path: &Path, size: usize) -> Option<Vec<u8>> {
    const MAX: u64 = 8 << 20;
    let mut bytes = Vec::new();
    // Bounded while reading, so a file that grows after a size check cannot get through.
    File::open(path)
        .ok()?
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX {
        return None;
    }
    let (rgba, width, height) = decode_rgba(&bytes)?;
    Some(shrink(&rgba, width, height, size))
}

/// Face strips by shape name, read once from Grok Bot's `app.asar`.
fn strips() -> &'static HashMap<String, Vec<u8>> {
    static STRIPS: OnceLock<HashMap<String, Vec<u8>>> = OnceLock::new();
    STRIPS.get_or_init(|| {
        crate::grok_bot_dir()
            .and_then(|dir| read_strips(&dir.join("resources").join("app.asar")))
            .unwrap_or_default()
    })
}

/// Reads the `bot-<shape>-face@2x.png` files of an Electron archive: 16 bytes of
/// sizes, a JSON index of the files, then their data.
fn read_strips(asar: &Path) -> Option<HashMap<String, Vec<u8>>> {
    let mut file = File::open(asar).ok()?;
    let mut head = [0u8; 16];
    file.read_exact(&mut head).ok()?;
    let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) as u64;
    let (index_size, json_len) = (word(4), word(12));
    if json_len > 64 << 20 {
        return None;
    }
    let mut json = vec![0; json_len as usize];
    file.read_exact(&mut json).ok()?;
    let index: Value = serde_json::from_slice(&json).ok()?;
    let dir = ASSETS
        .split('/')
        .fold(&index, |node, part| &node["files"][part]);
    let mut strips = HashMap::new();
    for (name, entry) in dir["files"].as_object()? {
        let Some(shape) = name
            .strip_prefix("bot-")
            .and_then(|name| name.strip_suffix("-face@2x.png"))
        else {
            continue;
        };
        let offset = entry["offset"]
            .as_str()
            .and_then(|at| at.parse::<u64>().ok());
        let (Some(offset), Some(size)) = (offset, entry["size"].as_u64()) else {
            continue;
        };
        if size > 1 << 20 {
            continue;
        }
        let mut png = vec![0; size as usize];
        let Some(start) = index_size
            .checked_add(8)
            .and_then(|base| base.checked_add(offset))
        else {
            continue;
        };
        if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut png).is_ok() {
            strips.insert(shape.to_string(), png);
        }
    }
    Some(strips)
}

/// A PNG as 8-bit RGBA pixels, with its width and height.
fn decode_rgba(png: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    let (width, height) = (info.width as usize, info.height as usize);
    if info.bit_depth != png::BitDepth::Eight || width == 0 || height == 0 {
        return None;
    }
    let channels = info.color_type.samples();
    let rgba = pixels[..width * height * channels]
        .chunks_exact(channels)
        .flat_map(|px| match *px {
            [g] => [g, g, g, 255],
            [g, a] => [g, g, g, a],
            [r, g, b] => [r, g, b, 255],
            [r, g, b, a] => [r, g, b, a],
            _ => [0; 4],
        })
        .collect();
    Some((rgba, width, height))
}

/// Alpha of the front-facing frame of a face strip.
fn front_alpha(png: &[u8]) -> Option<Vec<u8>> {
    let (rgba, width, height) = decode_rgba(png)?;
    if height != SIZE || width < SIZE {
        return None;
    }
    let frame = FRONT_FRAME.min(width / SIZE - 1);
    Some(
        (0..SIZE * SIZE)
            .map(|i| rgba[((i / SIZE) * width + frame * SIZE + i % SIZE) * 4 + 3])
            .collect(),
    )
}

/// The centred square of an image, resized to `size` by averaging the pixels each
/// output pixel covers. Colours are weighted by alpha, so clear edges stay clean.
pub(crate) fn shrink(rgba: &[u8], width: usize, height: usize, size: usize) -> Vec<u8> {
    let side = width.min(height);
    let (left, top) = ((width - side) / 2, (height - side) / 2);
    let span = |i: usize| {
        (
            i * side / size,
            ((i + 1) * side / size).max(i * side / size + 1),
        )
    };
    let mut out = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        let (y0, y1) = span(y);
        for x in 0..size {
            let (x0, x1) = span(x);
            let mut sum = [0u64; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let px = &rgba[((top + sy) * width + left + sx) * 4..][..4];
                    let alpha = px[3] as u64;
                    for c in 0..3 {
                        sum[c] += px[c] as u64 * alpha;
                    }
                    sum[3] += alpha;
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            let color = |c: usize| sum[c].checked_div(sum[3]).unwrap_or(0) as u8;
            out.extend_from_slice(&[color(0), color(1), color(2), (sum[3] / count) as u8]);
        }
    }
    out
}

/// Paints the silhouette in `color`. Holes the outside cannot reach are the eyes:
/// dark, or light on a dark body.
fn paint(alpha: &[u8], color: [u8; 3]) -> Vec<u8> {
    let clear = |i: usize| alpha[i] < 250;
    let mut outside = vec![false; SIZE * SIZE];
    let mut stack: Vec<usize> = (0..SIZE * SIZE)
        .filter(|&i| {
            let (x, y) = (i % SIZE, i / SIZE);
            (x == 0 || y == 0 || x == SIZE - 1 || y == SIZE - 1) && clear(i)
        })
        .collect();
    for &i in &stack {
        outside[i] = true;
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % SIZE, i / SIZE);
        let neighbours = [
            (x > 0).then(|| i - 1),
            (x + 1 < SIZE).then(|| i + 1),
            (y > 0).then(|| i - SIZE),
            (y + 1 < SIZE).then(|| i + SIZE),
        ];
        for j in neighbours.into_iter().flatten() {
            if !outside[j] && clear(j) {
                outside[j] = true;
                stack.push(j);
            }
        }
    }
    let luma = (color[0] as u32 * 30 + color[1] as u32 * 59 + color[2] as u32 * 11) / 100;
    let eye: u32 = if luma < 50 { 235 } else { 18 };
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for (i, &a) in alpha.iter().enumerate() {
        if outside[i] {
            rgba.extend_from_slice(&[color[0], color[1], color[2], a]);
        } else {
            let a = a as u32;
            let mix = |c: u8| ((c as u32 * a + eye * (255 - a)) / 255) as u8;
            rgba.extend_from_slice(&[mix(color[0]), mix(color[1]), mix(color[2]), 255]);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_that_are_not_png_are_refused() {
        let dir = std::env::temp_dir().join(format!("grokbot-photo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("text");
        std::fs::write(&text, b"not a picture, maybe a secret").unwrap();
        assert!(read_photo(&text, 8).is_none());
        let huge = dir.join("huge");
        std::fs::write(&huge, vec![0u8; (8 << 20) + 1]).unwrap();
        assert!(read_photo(&huge, 8).is_none());
        assert!(read_photo(&dir.join("missing"), 8).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn eyes_are_filled_and_the_outside_stays_clear() {
        // A square body with a one-pixel hole in it.
        let mut alpha = vec![0u8; SIZE * SIZE];
        for y in 8..28 {
            for x in 8..28 {
                alpha[y * SIZE + x] = 255;
            }
        }
        let hole = 16 * SIZE + 16;
        alpha[hole] = 0;
        let px = |rgba: &[u8], i: usize| rgba[i * 4..i * 4 + 4].to_vec();

        let red = paint(&alpha, [255, 38, 60]);
        assert_eq!(px(&red, 0), [255, 38, 60, 0]);
        assert_eq!(px(&red, 10 * SIZE + 10), [255, 38, 60, 255]);
        assert_eq!(px(&red, hole), [18, 18, 18, 255]);
        // A dark body gets light eyes.
        assert_eq!(px(&paint(&alpha, [0, 0, 0]), hole), [235, 235, 235, 255]);
    }

    #[test]
    fn photos_are_cropped_square_and_averaged() {
        // 4x2: a clear column, a red column, then two white columns.
        let mut rgba = Vec::new();
        for _ in 0..2 {
            for px in [
                [0, 0, 0, 0],
                [255, 0, 0, 255],
                [255, 255, 255, 255],
                [255, 255, 255, 255],
            ] {
                rgba.extend_from_slice(&px);
            }
        }
        // The centred 2x2 square is the red and the first white column.
        assert_eq!(
            shrink(&rgba, 4, 2, 2),
            [255, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 255, 255, 255, 255, 255]
        );
        // Averaging with a clear pixel keeps the colour and halves the alpha.
        let edge = [0, 0, 0, 0, 255, 0, 0, 255];
        assert_eq!(shrink(&edge, 2, 1, 1), [0, 0, 0, 0]);
        assert_eq!(
            shrink(
                &[0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255],
                2,
                2,
                1
            ),
            [255, 0, 0, 127]
        );

        // A grey PNG comes back as RGBA.
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 2, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[10, 200]).unwrap();
        writer.finish().unwrap();
        assert_eq!(
            decode_rgba(&png),
            Some((vec![10, 10, 10, 255, 200, 200, 200, 255], 2, 1))
        );
    }

    #[test]
    #[ignore = "Reads the installed Grok Bot app"]
    fn live_avatars() {
        let shapes = strips();
        println!("{} shapes: {:?}", shapes.len(), shapes.keys());
        for shape in shapes.keys() {
            assert!(avatar_rgba(shape, [0, 201, 114]).is_some(), "{shape}");
        }
        assert!(shapes.contains_key("blob"));
    }
}
