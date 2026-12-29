//! Fit an image to the G2 display and pack each quadrant as a 16-level BMP.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use image::{DynamicImage, ImageReader, Rgba, RgbaImage, imageops};

const WIDTH: u32 = 576;
const HEIGHT: u32 = 288;
const TILE_WIDTH: u32 = WIDTH / 2;
const TILE_HEIGHT: u32 = HEIGHT / 2;

pub struct Tile {
    pub id: u32,
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub bmp: Vec<u8>,
}

pub struct Picture {
    pub tiles: Vec<Tile>,
}

impl Picture {
    pub fn load(path: &Path) -> Result<Self> {
        let source = ImageReader::open(path)
            .and_then(ImageReader::with_guessed_format)
            .with_context(|| format!("Could not read {}", path.display()))?
            .decode()
            .with_context(|| format!("Could not decode {} as PNG or JPEG", path.display()))?;
        Self::render(source)
    }

    fn render(source: DynamicImage) -> Result<Self> {
        ensure!(
            source.width() > 0 && source.height() > 0,
            "Image dimensions must be positive"
        );
        // Scale once before tiling. Nearest-neighbor preserves sharp pixel art and text.
        let fitted = source
            .resize(WIDTH, HEIGHT, imageops::FilterType::Nearest)
            .into_rgba8();
        let left = (WIDTH - fitted.width()) / 2;
        let top = (HEIGHT - fitted.height()) / 2;
        let mut canvas = RgbaImage::new(WIDTH, HEIGHT);
        imageops::replace(&mut canvas, &fitted, left.into(), top.into());
        let tiles = (0..4)
            .map(|index| {
                let x = (index % 2) * TILE_WIDTH;
                let y = (index / 2) * TILE_HEIGHT;
                Tile {
                    id: 10 + index,
                    name: format!("t{index}"),
                    x,
                    y,
                    bmp: encode_quadrant(&canvas, x, y),
                }
            })
            .collect();
        Ok(Self { tiles })
    }

    /// Prime a newly created image page with one extra transfer of the first tile.
    pub fn transfers(&self) -> impl Iterator<Item = (bool, &Tile)> {
        self.tiles
            .first()
            .map(|tile| (true, tile))
            .into_iter()
            .chain(self.tiles.iter().map(|tile| (false, tile)))
    }
}

fn level(&Rgba([r, g, b, alpha]): &Rgba<u8>) -> u8 {
    // Composite onto black, then round BT.601 luma to the nearest palette entry.
    const MAX: u32 = 1000 * 255 * 255;
    let luma = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
    ((luma * u32::from(alpha) * 15 + MAX / 2) / MAX) as u8
}

fn encode_quadrant(canvas: &RgbaImage, x: u32, y: u32) -> Vec<u8> {
    // A row of 288 pixels is exactly 144 bytes, already aligned to four bytes.
    const PIXEL_BYTES: u32 = TILE_WIDTH / 2 * TILE_HEIGHT;
    const START: u32 = 14 + 40 + 16 * 4;
    let mut bmp = Vec::with_capacity((START + PIXEL_BYTES) as usize);
    bmp.extend(b"BM");
    bmp.extend((START + PIXEL_BYTES).to_le_bytes());
    bmp.extend([0; 4]); // reserved
    bmp.extend(START.to_le_bytes());

    // BITMAPINFOHEADER, uncompressed with a positive (bottom-up) height.
    bmp.extend(40u32.to_le_bytes());
    bmp.extend(TILE_WIDTH.to_le_bytes());
    bmp.extend(TILE_HEIGHT.to_le_bytes());
    bmp.extend(1u16.to_le_bytes()); // planes
    bmp.extend(4u16.to_le_bytes()); // bits per pixel
    bmp.extend(0u32.to_le_bytes()); // BI_RGB
    bmp.extend(PIXEL_BYTES.to_le_bytes());
    bmp.extend([0; 8]); // unspecified physical resolution
    bmp.extend(16u32.to_le_bytes());
    bmp.extend(0u32.to_le_bytes()); // all colors important
    for value in (0..=255u8).step_by(17) {
        bmp.extend([value, value, value, 0]);
    }

    for row in (y..y + TILE_HEIGHT).rev() {
        for col in (x..x + TILE_WIDTH).step_by(2) {
            let first = level(canvas.get_pixel(col, row));
            let second = level(canvas.get_pixel(col + 1, row));
            bmp.push((first << 4) | second);
        }
    }
    bmp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_quadrants_to_containers_and_primes_only_the_first() {
        let source = RgbaImage::from_fn(4, 2, |x, y| {
            let alpha = [[0, 85], [170, 255]][y as usize][x as usize / 2];
            Rgba([255, 255, 255, alpha])
        });
        let picture = Picture::render(source.into()).unwrap();
        let mut transfers = picture.transfers();
        let (warmup, first) = transfers.next().unwrap();
        assert!(warmup && std::ptr::eq(first, &picture.tiles[0]));
        for (index, (x, y)) in [(0, 0), (288, 0), (0, 144), (288, 144)]
            .into_iter()
            .enumerate()
        {
            let (warmup, tile) = transfers.next().unwrap();
            assert!(!warmup);
            assert_eq!(tile.id, 10 + index as u32);
            assert_eq!(tile.name, format!("t{index}"));
            assert_eq!((tile.x, tile.y), (x, y));
            assert!(
                tile.bmp[118..]
                    .iter()
                    .all(|&byte| byte == 0x55 * index as u8)
            );
        }
        assert!(transfers.next().is_none());
    }

    #[test]
    fn centers_a_square_and_preserves_black_margins() {
        let source = RgbaImage::from_pixel(1, 1, Rgba([255, 255, 255, 255]));
        let picture = Picture::render(source.into()).unwrap();
        assert_eq!(&picture.tiles[0].bmp[118 + 71..118 + 73], &[0, 255]);
        assert_eq!(&picture.tiles[1].bmp[118 + 71..118 + 73], &[255, 0]);
    }

    #[test]
    fn packs_bottom_up_with_left_pixel_in_high_nibble() {
        let mut source = RgbaImage::new(WIDTH, HEIGHT);
        source.put_pixel(0, 143, Rgba([255, 0, 0, 255]));
        source.put_pixel(1, 143, Rgba([0, 255, 0, 255]));
        source.put_pixel(0, 0, Rgba([0, 0, 255, 255]));
        let picture = Picture::render(source.into()).unwrap();
        let bmp = &picture.tiles[0].bmp;
        assert_eq!(bmp.len(), 20_854);
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(&bmp[10..14], &118u32.to_le_bytes());
        assert_eq!(&bmp[18..22], &288u32.to_le_bytes());
        assert_eq!(&bmp[22..26], &144u32.to_le_bytes());
        assert_eq!(&bmp[28..30], &4u16.to_le_bytes());
        assert_eq!(&bmp[114..118], &[255, 255, 255, 0]);
        assert_eq!(bmp[118], 0x49);
        assert_eq!(bmp[118 + 143 * 144], 0x20);
    }
}
