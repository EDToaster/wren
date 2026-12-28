//! `cargo run -p wren-ui-sim [out-dir] [filter]` writes a PNG of every state
//! of every screen design, at true size, plus one sheet per design at 2x.

use std::{fs::File, io::BufWriter, path::Path};

use wren_ui::{Color, HEIGHT, SCREENS, WIDTH, fixtures::STATES};

const W: usize = WIDTH as usize;
const H: usize = HEIGHT as usize;
const GAP: usize = 16;

fn save(path: &Path, w: usize, h: usize, rgb: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let mut e = png::Encoder::new(BufWriter::new(File::create(path)?), w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.write_header()?.write_image_data(rgb)?;
    Ok(())
}

/// The panel's corners are rounded; show what they hide.
fn hidden(x: usize, y: usize) -> bool {
    let c = i32::from(wren_ui::CORNER);
    let far = |v: usize, n: usize| (c - v as i32).max(v as i32 + 1 - (n as i32 - c)).max(0);
    far(x, W).pow(2) + far(y, H).pow(2) > c * c
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let out = args.next().unwrap_or_else(|| "target/screens".into());
    let filter = args.next().unwrap_or_default();
    std::fs::create_dir_all(&out)?;
    for (i, screen) in SCREENS.iter().enumerate() {
        let slug = screen.name().to_lowercase().replace(' ', "-");
        let mut shots: Vec<Vec<Color>> = Vec::new();
        for (state, make) in STATES {
            let name = format!("{slug}-{state}");
            if !name.contains(&filter) {
                continue;
            }
            let mut panel = make(i as u8).panel;
            for (at, px) in panel.iter_mut().enumerate() {
                if hidden(at % W, at / W) {
                    *px = Color(0);
                }
            }
            let rgb: Vec<u8> = panel.iter().flat_map(|c| c.rgb8()).collect();
            save(&Path::new(&out).join(format!("{name}.png")), W, H, &rgb)?;
            println!("{:>2} {name}", shots.len());
            shots.push(panel);
        }
        if shots.is_empty() {
            continue;
        }
        let cols = shots.len().min(4);
        let rows = shots.len().div_ceil(cols);
        let (sw, sh) = (cols * (W + GAP) + GAP, rows * (H + GAP) + GAP);
        let mut sheet = vec![90u8; sw * 2 * sh * 2 * 3];
        for (n, shot) in shots.iter().enumerate() {
            let (ox, oy) = (GAP + n % cols * (W + GAP), GAP + n / cols * (H + GAP));
            for (at, c) in shot.iter().enumerate() {
                let (x, y) = ((ox + at % W) * 2, (oy + at / W) * 2);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = ((y + dy) * sw * 2 + x + dx) * 3;
                    sheet[p..p + 3].copy_from_slice(&c.rgb8());
                }
            }
        }
        save(
            &Path::new(&out).join(format!("sheet-{slug}.png")),
            sw * 2,
            sh * 2,
            &sheet,
        )?;
    }
    Ok(())
}
