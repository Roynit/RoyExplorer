//! Generates RoyExplorer's icons:
//!
//!   cargo run -p genicon
//!
//! Reads `crates/app/assets/brand/royexplorer.svg` (large sizes, detailed) and `royexplorer-small.svg` (40 px
//! and below: solid, no gradients or shadows, aligned to a 32 px grid so the taskbar and
//! notification area stay crisp), and writes
//! - `crates/app/assets/brand/royexplorer.ico`: the exe icon (taskbar, title bar, Explorer), multi-size
//! - `crates/app/assets/brand/royexplorer-32.png`: the sidebar mark (16 px at 2x, small design)
//! - `crates/app/assets/brand/royexplorer-96.png`: the About page mark (48 px at 2x)
//! - `installer/wizard-*.bmp`: the installer's images (`installer/royexplorer.iss`) at 100%-200% scaling,
//!   32-bit with transparency so the wizard's light and dark backgrounds show through
//!
//! The outputs are committed; rerun only after changing the SVGs.

#![expect(
    clippy::print_stdout,
    clippy::expect_used,
    reason = "command-line tool: prints progress and stops on errors"
)]

use std::path::Path;

use resvg::{tiny_skia, usvg};

/// Sizes Windows uses (16/24/32/48 at 100%-300% scaling, plus large icons).
const ICO_SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
/// Below this size the small variant is used.
const SMALL_MAX: u32 = 40;

fn render(tree: &usvg::Tree, size: u32) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
}

/// tiny-skia uses premultiplied alpha; ico and PNG want straight RGBA.
fn straight_rgba(pixmap: &tiny_skia::Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn main() {
    // Preview: `cargo run -p genicon -- preview <svg> <out dir>` writes PNGs at a few taskbar
    // sizes for comparing designs.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("preview") && args.len() == 3 {
        let svg = std::fs::read(&args[1]).expect("read SVG");
        let tree = usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("parse SVG");
        let out = Path::new(&args[2]);
        for size in [16, 24, 32, 48, 256] {
            let pixmap = render(&tree, size);
            let image = ico::IconImage::from_rgba_data(size, size, straight_rgba(&pixmap));
            let file = std::fs::File::create(out.join(format!("{size}.png"))).expect("write PNG");
            image.write_png(file).expect("write PNG");
        }
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/app/assets/brand");
    let load = |name: &str| {
        let svg = std::fs::read(root.join(name)).expect("read SVG");
        usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("parse SVG")
    };
    let tree = load("royexplorer.svg");
    let small = load("royexplorer-small.svg");

    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICO_SIZES {
        let pixmap = render(if size <= SMALL_MAX { &small } else { &tree }, size);
        let image = ico::IconImage::from_rgba_data(size, size, straight_rgba(&pixmap));
        dir.add_entry(ico::IconDirEntry::encode(&image).expect("encode icon"));
    }
    let file = std::fs::File::create(root.join("royexplorer.ico")).expect("write royexplorer.ico");
    dir.write(file).expect("write royexplorer.ico");

    // In-app marks at 2x: the sidebar's 16 px mark uses the small design, the About page's 48 px
    // mark the detailed one.
    for (name, source, size) in [
        ("royexplorer-32.png", &small, 32),
        ("royexplorer-96.png", &tree, 96),
    ] {
        let png = render(source, size);
        let image = ico::IconImage::from_rgba_data(size, size, straight_rgba(&png));
        let file = std::fs::File::create(root.join(name)).expect("write PNG");
        image.write_png(file).expect("write PNG");
    }
    installer_images(&tree);
    println!("generated {}", root.display());
}

/// Inno Setup's scaling steps; its images come in one file per step.
const SCALES: [(u32, &str); 5] = [
    (100, "100"),
    (125, "125"),
    (150, "150"),
    (175, "175"),
    (200, "200"),
];

/// The wizard's images: the mark in the corner of inner pages (55 px at 100%) and the side panel of
/// the first and last page (164x314 at 100%) with the mark near the top.
fn installer_images(tree: &usvg::Tree) {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer");
    std::fs::create_dir_all(&out).expect("create installer/");
    for (scale, tag) in SCALES {
        let px = |n: u32| n * scale / 100;
        let small = render(tree, px(55));
        write_bmp(&out.join(format!("wizard-small-{tag}.bmp")), &small);
        let mut panel = tiny_skia::Pixmap::new(px(164), px(314)).expect("pixmap");
        night_sky(&mut panel);
        let mark = render(tree, px(112));
        panel.draw_pixmap(
            i32::try_from(px(26)).expect("fits"),
            i32::try_from(px(56)).expect("fits"),
            mark.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
        write_bmp(&out.join(format!("wizard-{tag}.bmp")), &panel);
    }
}

/// The side panel's backdrop: deep indigo fading to near-black, with a soft blue glow behind the mark,
/// the same night the Roynit site sits in.
fn night_sky(panel: &mut tiny_skia::Pixmap) {
    let (w, h) = (panel.width() as f32, panel.height() as f32);
    let stop = |at: f32, r: u8, g: u8, b: u8, a: u8| {
        tiny_skia::GradientStop::new(at, tiny_skia::Color::from_rgba8(r, g, b, a))
    };
    let rect = tiny_skia::Rect::from_xywh(0.0, 0.0, w, h).expect("rect");
    let mut paint = tiny_skia::Paint {
        shader: tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(0.0, 0.0),
            tiny_skia::Point::from_xy(w * 0.4, h),
            vec![
                stop(0.0, 0x2a, 0x1f, 0x6b, 255),
                stop(0.55, 0x12, 0x14, 0x35, 255),
                stop(1.0, 0x07, 0x08, 0x14, 255),
            ],
            tiny_skia::SpreadMode::Pad,
            tiny_skia::Transform::identity(),
        )
        .expect("gradient"),
        ..Default::default()
    };
    panel.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
    paint.shader = tiny_skia::RadialGradient::new(
        tiny_skia::Point::from_xy(w / 2.0, h * 0.29),
        0.0,
        tiny_skia::Point::from_xy(w / 2.0, h * 0.29),
        w * 0.75,
        vec![
            stop(0.0, 0x52, 0xc7, 0xff, 90),
            stop(1.0, 0x52, 0xc7, 0xff, 0),
        ],
        tiny_skia::SpreadMode::Pad,
        tiny_skia::Transform::identity(),
    )
    .expect("gradient");
    panel.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
}

/// A 32-bit bottom-up BMP with straight alpha (`WizardImageAlphaFormat=defined`).
fn write_bmp(path: &Path, pixmap: &tiny_skia::Pixmap) {
    let (w, h) = (pixmap.width(), pixmap.height());
    let rgba = straight_rgba(pixmap);
    let row = (w * 4) as usize;
    let data_len = row * h as usize;
    let mut bytes = Vec::with_capacity(54 + data_len);
    let file_len = u32::try_from(54 + data_len).expect("fits");
    let w32 = i32::try_from(w).expect("fits");
    let h32 = i32::try_from(h).expect("fits");
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&file_len.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&54u32.to_le_bytes());
    bytes.extend_from_slice(&40u32.to_le_bytes());
    bytes.extend_from_slice(&w32.to_le_bytes());
    bytes.extend_from_slice(&h32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(&[0; 4]); // BI_RGB
    bytes.extend_from_slice(&u32::try_from(data_len).expect("fits").to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    for y in (0..h as usize).rev() {
        for px in rgba[y * row..(y + 1) * row].as_chunks::<4>().0 {
            bytes.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    std::fs::write(path, bytes).expect("write BMP");
}
