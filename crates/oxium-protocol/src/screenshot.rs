use crate::arena::{RectI16, UiArenaSnapshot, UiRole};

/// Renders a `UiArenaSnapshot` into a valid, dependency-free 24-bit RGB PNG image
/// (scaled down by `scale_div`, e.g. 4 -> 270x600) with optional highlighted target bounds.
/// Real Android/iOS devices return native `UiAutomation.takeScreenshot()` / `XCUIScreen` PNG bytes;
/// VirtualLoopback and wireframe fallbacks use this deterministic pure-Rust renderer.
pub fn render_arena_wireframe_png(
    arena: &UiArenaSnapshot,
    highlight: Option<RectI16>,
    scale_div: u16,
) -> Vec<u8> {
    let div = scale_div.max(1) as i32;
    let w = ((arena.screen_width.max(64) as i32) / div).clamp(64, 1080) as usize;
    let h = ((arena.screen_height.max(64) as i32) / div).clamp(64, 2400) as usize;

    // Background dark slate (#12161F)
    let mut rgb = vec![0u8; w * h * 3];
    for px in rgb.chunks_exact_mut(3) {
        px[0] = 0x12;
        px[1] = 0x16;
        px[2] = 0x1F;
    }

    for node in &arena.nodes {
        if !node.is_visible() {
            continue;
        }
        let x0 = ((i32::from(node.bounds.x)) / div).clamp(0, w as i32 - 1) as usize;
        let y0 = ((i32::from(node.bounds.y)) / div).clamp(0, h as i32 - 1) as usize;
        let x1 = ((i32::from(node.bounds.x) + i32::from(node.bounds.w)) / div)
            .clamp(0, w as i32) as usize;
        let y1 = ((i32::from(node.bounds.y) + i32::from(node.bounds.h)) / div)
            .clamp(0, h as i32) as usize;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }

        let (fill, border) = match node.role_enum() {
            UiRole::Window => ([0x18, 0x1E, 0x29], [0x2A, 0x34, 0x46]),
            UiRole::Button => ([0x1D, 0x4E, 0xD8], [0x60, 0xA5, 0xFA]),
            UiRole::TextInput => ([0x1F, 0x29, 0x37], [0x94, 0xA3, 0xB8]),
            UiRole::Alert | UiRole::Dialog => ([0x7F, 0x1D, 0x1D], [0xF8, 0x71, 0x71]),
            _ => ([0x22, 0x2B, 0x3A], [0x47, 0x55, 0x69]),
        };

        if node.role_enum() != UiRole::Window {
            fill_rect(&mut rgb, w, h, x0, y0, x1, y1, fill);
        }
        stroke_rect(&mut rgb, w, h, x0, y0, x1, y1, border, 2);
    }

    if let Some(hl) = highlight {
        let x0 = ((i32::from(hl.x)) / div).clamp(0, w as i32 - 1) as usize;
        let y0 = ((i32::from(hl.y)) / div).clamp(0, h as i32 - 1) as usize;
        let x1 = ((i32::from(hl.x) + i32::from(hl.w)) / div).clamp(0, w as i32) as usize;
        let y1 = ((i32::from(hl.y) + i32::from(hl.h)) / div).clamp(0, h as i32) as usize;
        if x1 > x0 && y1 > y0 {
            stroke_rect(&mut rgb, w, h, x0, y0, x1, y1, [0xEF, 0x44, 0x44], 3);
        }
    }

    encode_uncompressed_png(w as u32, h as u32, &rgb)
}

fn fill_rect(
    rgb: &mut [u8],
    w: usize,
    h: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    color: [u8; 3],
) {
    for y in y0..y1.min(h) {
        let row_off = y * w * 3;
        for x in x0..x1.min(w) {
            let idx = row_off + x * 3;
            rgb[idx..idx + 3].copy_from_slice(&color);
        }
    }
}

fn stroke_rect(
    rgb: &mut [u8],
    w: usize,
    h: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    color: [u8; 3],
    thickness: usize,
) {
    fill_rect(rgb, w, h, x0, y0, x1, (y0 + thickness).min(y1), color);
    fill_rect(rgb, w, h, x0, y1.saturating_sub(thickness), x1, y1, color);
    fill_rect(rgb, w, h, x0, y0, (x0 + thickness).min(x1), y1, color);
    fill_rect(rgb, w, h, x1.saturating_sub(thickness), y0, x1, y1, color);
}

/// Minimal standard-compliant PNG encoder (ColorType 2 RGB, zlib stored deflate blocks + Adler32 + CRC32).
fn encode_uncompressed_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row_len = (width as usize) * 3;
    // Raw scanlines: 1 filter byte (0x00 None) + RGB bytes per row
    let mut raw = Vec::with_capacity((row_len + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0x00);
        let start = y * row_len;
        raw.extend_from_slice(&rgb[start..start + row_len]);
    }

    // Wrap raw scanlines in valid RFC 1950 zlib stream with stored (BTYPE=00) blocks (max 65535 bytes each)
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]); // CMF=0x78 (deflate, 32K window), FLG=0x01
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65_535).collect()
    };
    for (i, chunk) in chunks.iter().enumerate() {
        let is_last = i + 1 == chunks.len();
        zlib.push(u8::from(is_last));
        let len = chunk.len() as u16;
        let nlen = !len;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&nlen.to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG magic

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // color type: Truecolor RGB
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
