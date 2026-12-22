//! PDF/X-1a flattening of an area wider or taller than one image: the image tiles leave no seam
//! in an anti-aliased preview. Each tile is a stack (the process image, then one tint image per
//! spot ink), and a previewer blends each image's edge pixel with what lies below it. So at every
//! seam the tile drawn first reaches under the next one, and each ink is drawn for all the tiles
//! before the next ink: a tile's process image never lands on its neighbour's spot ink.

use serde_json::{Value, json};

use super::*;
use craft_geom::Rect;
use vectorcraft_doc::{Document, Node, NodeKind};

/// How far, in points, the tile drawn first must reach under the next one: two pixels of a
/// 72 ppi preview, so the seam pixel is covered in full at that size and larger.
const UNDER: f64 = 2.0;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e:?}"))
}

/// A rectangle at (`x`, `y`) of `w` × `h` points painted with the `PMS Purple` spot ink under a
/// half-opaque process rectangle that covers it.
fn spot_under_see_through(s: &mut Session, [x, y, w, h]: [f64; 4]) {
    let spot = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"ids": [spot], "swatch": "PMS Purple"}));
    run(s, "paint.setStroke", json!({"ids": [spot], "none": true}));
    let over = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"ids": [over], "color": {"c": 0.0, "m": 0.4, "y": 0.0, "k": 0.0}}));
    run(s, "paint.setStroke", json!({"ids": [over], "none": true}));
    run(s, "transparency.set", json!({"ids": [over], "opacity": 50}));
}

/// The document a PDF/X-1a export with `flattener` options writes for `s`.
fn flattened_for_x1a(s: &Session, flattener: Value) -> Document {
    let doc = &s.doc().unwrap().doc;
    let p = json!({"standard": "pdfX1a", "flattener": flattener});
    let set = pdf::resolve("document.exportPdf", &p, &[]).unwrap();
    let regions: Vec<Rect> = doc.artboards.iter().map(|a| a.rect).collect();
    let (flat, flattened, _) = pdf::flatten_for("document.exportPdf", doc, &set, &p, &regions).unwrap();
    assert!(flattened.is_some(), "flattened");
    flat.unwrap()
}

/// One image of a tile, in paint order: which tile (its frame), what it paints (`None`: the
/// process inks, else the spot ink), and what of it shows inside the clipping paths around it.
#[derive(Debug)]
struct Drawn {
    frame: Rect,
    ink: Option<String>,
    shown: Rect,
}

fn drawn_images(doc: &Document) -> Vec<Drawn> {
    fn visit(n: &Node, clip: Option<Rect>, out: &mut Vec<Drawn>) {
        let within = |r: Rect| clip.map_or(r, |c| c.intersect(r));
        if let NodeKind::Image(im) = &n.kind {
            let frame = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, im.width as f64, im.height as f64));
            let ink = n.extras().colorize.as_ref().and_then(|p| match &**p {
                vectorcraft_color::Paint::Solid { swatch, .. } => swatch.clone(),
                _ => None,
            });
            out.push(Drawn { frame, ink, shown: within(frame) });
        }
        let clip = if n.clips() { n.visual_bounds().map(within) } else { clip };
        for c in n.children().into_iter().flatten() {
            visit(c, clip, out);
        }
    }
    let mut out = vec![];
    for l in &doc.layers {
        visit(l, None, &mut out);
    }
    out
}

/// The length two intervals share (negative when apart).
fn shared(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    a1.min(b1) - a0.max(b0)
}

/// Checks every pair of neighbouring tiles of `images`: the image drawn first reaches [`UNDER`]
/// points under the other, and no image is drawn over a neighbour's image of a later ink.
/// → what is wrong.
fn seam_faults(images: &[Drawn]) -> Vec<String> {
    let close = |a: f64, b: f64| (a - b).abs() < 0.5;
    let mut inks: Vec<Option<String>> = vec![None];
    for d in images {
        if !inks.contains(&d.ink) {
            inks.push(d.ink.clone());
        }
    }
    let layer = |d: &Drawn| inks.iter().position(|i| *i == d.ink).unwrap();
    let mut wrong = vec![];
    for (i, a) in images.iter().enumerate() {
        for b in &images[i + 1..] {
            let (fa, fb) = (a.frame, b.frame);
            if close(fa.x0, fb.x0) && close(fa.y0, fb.y0) {
                continue; // the same tile
            }
            // Side by side (a row of tiles) or one above the other (a column).
            let across = shared(fa.y0, fa.y1, fb.y0, fb.y1) > 1.0 && shared(fa.x0, fa.x1, fb.x0, fb.x1) > -0.5;
            let down = shared(fa.x0, fa.x1, fb.x0, fb.x1) > 1.0 && shared(fa.y0, fa.y1, fb.y0, fb.y1) > -0.5;
            if !across && !down {
                continue;
            }
            if layer(a) > layer(b) {
                wrong.push(format!("{:?} of the tile at {:?} is drawn over {:?} of its neighbour at {:?}", b.ink, fb.origin(), a.ink, fa.origin()));
            }
            if a.ink == b.ink {
                let (sa, sb) = (a.shown, b.shown);
                let under = if across { shared(sa.x0, sa.x1, sb.x0, sb.x1) } else { shared(sa.y0, sa.y1, sb.y0, sb.y1) };
                if under < UNDER - 1e-6 {
                    wrong.push(format!("{:?} of the tile at {:?} reaches {under:.3} pt under the one at {:?}", a.ink, fa.origin(), fb.origin()));
                }
            }
        }
    }
    wrong
}

#[test]
fn pdfx_1a_image_tiles_reach_under_their_neighbours_ink_by_ink() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 520, "height": 520, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "PMS Purple", "spot": true, "color": {"c": 0.7, "m": 0.8, "y": 0.0, "k": 0.0}}));
    // 500 points at 1200 ppi is over 64 million pixels: two by two tiles of 8,000 pixels a side.
    spot_under_see_through(&mut s, [10.0, 10.0, 500.0, 500.0]);
    let flat = flattened_for_x1a(&s, json!({"lineArtPpi": 1200, "balance": 0}));
    let images = drawn_images(&flat);
    let tiles = |ink: Option<&str>| images.iter().filter(|d| d.ink.as_deref() == ink).count();
    assert!(tiles(None) == 4 && tiles(Some("PMS Purple")) == 4, "two by two tiles, process and spot: {images:#?}");
    let wrong = seam_faults(&images);
    assert!(wrong.is_empty(), "{wrong:#?}\n{images:#?}");
}
