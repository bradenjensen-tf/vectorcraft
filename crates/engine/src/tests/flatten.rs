//! Object → Flatten Transparency (M3.91): atomic regions with the composited colours, rasterized
//! complex regions, the options and presets, undo and the look of the result.

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
use vectorcraft_geom::{BezPath, Point, Rect, Shape};
use vectorcraft_render::{Rendered, Renderer};

use crate::tests_expand::{RANDOM_CASES, random_transforms};
use crate::tests_menucmds::{place_undecodable_png, warns_undecoded};
use crate::*;

/// Colours here go through the process-wide colour settings, which the colour management tests
/// change: one at a time with them.
fn settings_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

/// An unstroked rectangle filled with `color`.
fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: &str) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"color": color, "ids": [id]}));
    run(s, "paint.setStroke", json!({"none": true, "ids": [id]}));
    id
}

fn node(s: &Session, id: u64) -> Node {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone()
}

fn exists(s: &Session, id: u64) -> bool {
    s.doc().unwrap().doc.node(NodeId(id)).is_some()
}

/// The document over white at 1 px per point.
fn picture(s: &Session) -> Rendered {
    Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true)
}

fn flatten(s: &mut Session, p: Value) -> (Vec<u64>, u64, u64) {
    let r = run(s, "object.flattenTransparency", p);
    let ids = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    (ids, r["vector"].as_u64().unwrap(), r["rasterized"].as_u64().unwrap())
}

fn outline(n: &Node) -> BezPath {
    match &n.kind {
        NodeKind::Path { path, .. } => path.to_bezpath(),
        NodeKind::Compound { children, .. } => children.iter().fold(BezPath::new(), |mut bp, c| {
            bp.extend(outline(c));
            bp
        }),
        _ => panic!("a region is a path: {}", n.kind_label()),
    }
}

/// The flat-colour regions in a flattened group.
fn regions(s: &Session, group: u64) -> Vec<Node> {
    let g = node(s, group);
    g.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).map(|c| (**c).clone()).collect()
}

/// A pixel centre well inside `n` (2 pt from its edges).
fn interior(n: &Node) -> Option<Point> {
    let bp = outline(n);
    let b = bp.bounding_box();
    let inside = |p: Point| [(0.0, 0.0), (2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)].iter().all(|(dx, dy)| bp.winding(p + (*dx, *dy)) != 0);
    (b.y0.floor() as i32..b.y1.ceil() as i32)
        .flat_map(|y| (b.x0.floor() as i32..b.x1.ceil() as i32).map(move |x| Point::new(x as f64 + 0.5, y as f64 + 0.5)))
        .find(|p| inside(*p))
}

/// A region's colour over white, as 8-bit RGB.
fn shown(n: &Node) -> [u8; 3] {
    let AppearanceItem::Fill(f) = &n.appearance.items[0] else { panic!("a region has one fill") };
    let [r, g, b] = f.paint.color().unwrap().to_rgb();
    let a = n.opacity;
    let q = |v: f32| ((v * a + 1.0 - a) * 255.0).round() as u8;
    [q(r), q(g), q(b)]
}

fn pixel(img: &Rendered, p: Point) -> [u8; 3] {
    let [r, g, b, _] = img.pixel(p.x as u32, p.y as u32);
    [r, g, b]
}

/// Every region of `group` shows the colour `before` had inside it, within `tol`/255: 1 where the
/// renderer composites once, 2 where it rounds a group's 8-bit pixels again (the regions' own
/// colours are exact).
fn assert_regions_match(s: &Session, before: &Rendered, group: u64, tol: u8, what: &str) {
    let regions = regions(s, group);
    assert!(!regions.is_empty(), "{what}: no regions");
    for r in &regions {
        let Some(p) = interior(r) else { continue };
        let (want, got) = (pixel(before, p), shown(r));
        assert!(want.iter().zip(got).all(|(a, b)| a.abs_diff(b) <= tol), "{what}: at {p:?} the art showed {want:?}, the region has {got:?}");
    }
}

/// Share of pixels whose colour moved by more than 8/255.
fn changed(a: &Rendered, b: &Rendered) -> f64 {
    let n = a
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.pixels.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8))
        .count();
    n as f64 / (a.pixels.len() / 4) as f64
}

#[test]
fn two_half_transparent_rects_give_three_regions_with_their_pixels() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
    let before = picture(&s);
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b]}));
    assert_eq!((ids.len(), vector, rasterized), (1, 3, 0));
    assert!(!exists(&s, a) && !exists(&s, b), "the objects are replaced");
    let rs = regions(&s, ids[0]);
    assert_eq!(rs.len(), 3);
    assert!(rs.iter().all(|r| r.opacity == 1.0 && r.has_default_transparency()), "regions are opaque");
    assert_regions_match(&s, &before, ids[0], 1, "50% rects");
    // Red alone over white is pink; blue over red over white is purple.
    let at = |p: Point| rs.iter().find(|r| outline(r).winding(p) != 0).map(shown).unwrap();
    assert_eq!(at(Point::new(30.0, 30.0)), [255, 128, 128]);
    assert!(at(Point::new(85.0, 85.0)).iter().zip([128, 64, 191]).all(|(x, y)| x.abs_diff(y) <= 1), "{:?}", at(Point::new(85.0, 85.0)));
    assert_eq!(s.doc().unwrap().selection.objects, vec![NodeId(ids[0])]);
}

#[test]
fn every_blend_mode_flattens_to_its_pixels() {
    let _settings = settings_lock();
    for mode in BlendMode::ALL {
        // Normal at full opacity is no transparency: nothing to flatten.
        for opacity in if mode == BlendMode::Normal { &[70][..] } else { &[100, 70][..] } {
            let mut s = session();
            let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#cc6633");
            let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#4d99e6");
            run(&mut s, "transparency.set", json!({"ids": [b], "blend": mode.label(), "opacity": opacity}));
            let before = picture(&s);
            let (ids, vector, _) = flatten(&mut s, json!({"ids": [a, b]}));
            assert_eq!(vector, 3, "{mode:?}");
            // The renderer rounds the blended source again before mixing it in by its opacity.
            assert_regions_match(&s, &before, ids[0], 2, &format!("{mode:?} at {opacity}%"));
            // The overlap is the reference formula's colour.
            let [r, g, b] = [0xcc, 0x66, 0x33].map(|v| v as f32 / 255.0);
            let src = [0x4d, 0x99, 0xe6].map(|v| v as f32 / 255.0);
            let want = vectorcraft_color::blend::composite(mode, [r, g, b, 1.0], [src[0], src[1], src[2], *opacity as f32 / 100.0]);
            let overlap = regions(&s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(85.0, 85.0)) != 0).unwrap();
            let got = shown(&overlap);
            assert!((0..3).all(|i| (want[i] * 255.0 - got[i] as f32).abs() <= 0.5 + 1e-3), "{mode:?} at {opacity}%: {got:?} vs {want:?}");
        }
    }
}

#[test]
fn groups_flatten_as_they_composite() {
    let _settings = settings_lock();
    type Setup = fn(&mut Session, u64, u64, u64);
    let cases: [(&str, Setup); 8] = [
        ("group with its own fill", |s, _, b, c| {
            run(s, "select.set", json!({"ids": [b, c]}));
            let g = run(s, "object.group", json!({}))["id"].clone();
            run(s, "appearance.addFill", json!({"ids": [g]}));
            run(s, "appearance.setItem", json!({"ids": [g], "index": 0, "color": "#ffff00", "opacity": 50, "blend": "Multiply"}));
        }),
        ("knockout shape", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            run(s, "transparency.set", json!({"ids": [c], "opacity": 40, "knockoutShape": true}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("knockout group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b, c], "opacity": 50}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("non-isolated group with opacity", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
        ("isolated group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Difference"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 80, "isolate": true}));
        }),
        ("blending group with blending content", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"blend": "Screen", "opacity": 90}));
        }),
        ("non-isolated knockout group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply", "opacity": 80}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("clip group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            let e = run(s, "shape.ellipse", json!({"x": 40, "y": 40, "width": 120, "height": 120}))["id"].clone();
            run(s, "select.set", json!({"ids": [b, c, e]}));
            run(s, "object.clippingMask.make", json!({}));
        }),
    ];
    for (what, setup) in cases {
        let mut s = session();
        let a = rect(&mut s, 0.0, 80.0, 200.0, 40.0, "#33aa55");
        let b = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#e04020");
        let c = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#2060e0");
        setup(&mut s, a, b, c);
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({}));
        assert!(ids.len() == 1 && vector >= 3 && rasterized == 0, "{what}: {ids:?} {vector} {rasterized}");
        assert_regions_match(&s, &before, ids[0], 2, what);
        assert!(changed(&before, &picture(&s)) < 0.02, "{what}: the look changed");
    }
}

#[test]
fn balance_trades_vector_regions_for_an_image() {
    let _settings = settings_lock();
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff8000");
        let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0080ff");
        run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50, "blend": "Multiply"}));
        (s, a, b)
    };
    let (mut s, a, b) = setup();
    assert_eq!(flatten(&mut s, json!({"ids": [a, b], "balance": 100})).1, 3);
    let (mut s, a, b) = setup();
    let before = picture(&s);
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b], "balance": 0, "clipComplexRegions": true, "lineArtPpi": 144}));
    assert_eq!((vector, rasterized), (0, 1));
    let g = node(&s, ids[0]);
    let clip = &g.children().unwrap()[0];
    assert!(clip.clips(), "clipped to the regions");
    let NodeKind::Image(im) = &clip.children().unwrap()[1].kind else { panic!("an image") };
    assert!(im.width >= 300, "at the line art resolution: {}", im.width);
    assert!(changed(&before, &picture(&s)) < 0.02);
    // Unclipped, the image is a plain rectangle.
    let (mut s, a, b) = setup();
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b], "balance": 0, "clipComplexRegions": false}));
    assert!(matches!(node(&s, ids[0]).children().unwrap()[0].kind, NodeKind::Image(_)));
    assert!(changed(&before, &picture(&s)) < 0.02);
    // In between, a group splitting into more regions than the balance allows is rasterized.
    let (mut s, a, b) = setup();
    assert_eq!(flatten(&mut s, json!({"ids": [a, b], "balance": 5})).2, 1);
}

/// The balance's region limit, `10^(balance/20)` rounded down, is the most regions a group keeps.
#[test]
fn the_region_limit_is_the_most_regions_the_balance_keeps() {
    use crate::cmd::FlattenOptions;
    for balance in [0.0, 1.0, 5.0, 16.0, 17.0, 20.0, 40.0, 60.0, 75.0, 99.0, 99.99, 100.0] {
        for clip in [false, true] {
            let o = FlattenOptions::from_params(&json!({"balance": balance, "clipComplexRegions": clip})).unwrap();
            match o.region_limit() {
                Some(n) => {
                    assert!(!o.rasterize_all(n) && o.rasterize_all(n + 1), "balance {balance}: limit {n}");
                    assert!(!clip, "balance {balance}: a limit with Clip Complex Regions");
                }
                None => assert!(clip || balance <= 0.0 || balance >= 100.0, "balance {balance}: no limit"),
            }
        }
    }
}

/// A row of four half-transparent rectangles splits into 7 regions. Under the balance's region
/// limit (10), at it (7), just over it (6) and far over it (1), Flatten Transparency, the flattened
/// document and the EPS file come out as they do when every region is built.
#[test]
fn groups_over_the_region_limit_flatten_as_with_every_region_built() {
    use crate::cmd::FlattenOptions;
    use crate::cmd::flatten::{flatten_document, with_every_region as every};
    let _settings = settings_lock();
    let setup = || {
        let mut s = session();
        let ids: Vec<u64> = (0..4).map(|k| rect(&mut s, 10.0 + 30.0 * f64::from(k), 10.0, 40.0, 60.0, "#ff8000")).collect();
        run(&mut s, "transparency.set", json!({"ids": ids, "opacity": 50}));
        (s, ids)
    };
    let eps = |s: &mut Session, balance: u32| {
        let r = run(s, "document.exportEps", json!({"flattener": {"balance": balance}, "previewFormat": "none", "thumbnails": false}));
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        String::from_utf8_lossy(&bytes).lines().filter(|l| !l.contains("CreationDate")).collect::<Vec<_>>().join("\n")
    };
    for (balance, vector, rasterized) in [(20, 7, 0), (17, 7, 0), (16, 0, 1), (5, 0, 1)] {
        let (mut s, _) = setup();
        let o = FlattenOptions::from_params(&json!({"balance": balance})).unwrap();
        let src = s.doc().unwrap().doc.clone();
        let flat = flatten_document(&src, &o).unwrap();
        assert!(flat == every(|| flatten_document(&src, &o).unwrap()), "balance {balance}: flattened document");
        assert_eq!(eps(&mut s, balance), every(|| eps(&mut s, balance)), "balance {balance}: EPS");
        let (mut s, ids) = setup();
        let got = flatten(&mut s, json!({"ids": ids, "balance": balance}));
        assert_eq!((got.1, got.2), (vector, rasterized), "balance {balance}");
        let (mut t, ids) = setup();
        let want = every(|| flatten(&mut t, json!({"ids": ids, "balance": balance})));
        assert_eq!(got, want, "balance {balance}");
        // The two documents were made apart, so their creation times can differ.
        let (a, b) = (&s.doc().unwrap().doc, &t.doc().unwrap().doc);
        assert!(a.layers == b.layers && a.images == b.images, "balance {balance}: Flatten Transparency");
    }
}

#[test]
fn gradients_rasterize_and_flat_areas_stay_vector() {
    let _settings = settings_lock();
    for clip in [true, false] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
        run(
            &mut s,
            "paint.setFill",
            json!({"ids": [g], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
        );
        let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
        run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
        let before = picture(&s);
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [g, t], "preset": "high", "clipComplexRegions": clip}));
        assert_eq!(rasterized, 1, "clip {clip}");
        assert!(vector >= 1, "the green alone stays vector (clip {clip})");
        assert_regions_match(&s, &before, ids[0], 1, "gradient");
        assert!(changed(&before, &picture(&s)) < 0.02, "clip {clip}");
    }
}

/// A rasterized area is stored as a PNG written with fast compression: its zlib header (RFC 1950)
/// gives compression level 0, the fastest.
#[test]
fn rasterized_areas_are_png_with_fast_compression() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [g], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
    );
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 40}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
    let mut keys = vec![];
    node(&s, ids[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            keys.push(im.key.clone());
        }
    });
    let [key] = &keys[..] else { panic!("one image: {keys:?}") };
    let png = &s.doc().unwrap().doc.images[key].bytes;
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG");
    let mut at = 8;
    let level = loop {
        let (Some(len), Some(kind)) = (png.get(at..at + 4), png.get(at + 4..at + 8)) else { panic!("a PNG with image data") };
        if kind == b"IDAT" {
            break png[at + 9] >> 6;
        }
        at += 12 + u32::from_be_bytes(len.try_into().unwrap()) as usize;
    };
    assert_eq!(level, 0, "zlib FLEVEL of the stored PNG");
}

#[test]
fn a_long_rasterized_area_is_placed_whole() {
    let _settings = settings_lock();
    let mut s = session();
    // 5569 pt long: more than the renderer's 32,768 pixels a side at the 64 Mpx limit's scale.
    // Tiling produces multiple images that together cover the region at full ppi.
    let g = rect(&mut s, 10.0, 10.0, 100.0, 5569.0, "#000000");
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [g], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
    );
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 40}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "lineArtPpi": 1200, "gradientPpi": 1200}));
    assert!(rasterized >= 1, "at least one image tile");
    let mut placed = vec![];
    node(&s, ids[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            placed.push((im.height, im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)))));
        }
    });
    assert!(!placed.is_empty(), "has image tiles: {placed:?}");
    // Each tile must stay within renderer limits
    for (height, _) in &placed {
        assert!(*height <= vectorcraft_render::MAX_RASTER_SIDE, "{height} pixels");
    }
    // Tiles together cover the whole strip (union of all tile bounds)
    let min_y = placed.iter().map(|(_, b)| b.y0).fold(f64::INFINITY, f64::min);
    let max_y = placed.iter().map(|(_, b)| b.y1).fold(f64::NEG_INFINITY, f64::max);
    assert!(min_y <= 10.0 && max_y >= 5579.0, "the tiles cover the strip: y0={min_y}, y1={max_y}");
}

#[test]
fn flatten_says_when_an_image_could_not_be_decoded() {
    let _settings = settings_lock();
    let mut s = session();
    let cut = place_undecodable_png(&mut s).0;
    let t = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#20c040");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [cut, t]}));
    assert!(warns_undecoded(&r), "{r}");
    assert_eq!(r["rasterized"], 1, "the image area is still flattened: {r}");
}

#[test]
fn flatten_is_one_undo_step() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let steps = s.doc().unwrap().history.undo.len();
    let doc = s.doc().unwrap().doc.clone();
    flatten(&mut s, json!({"ids": [a, b]}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Flatten Transparency");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, doc.layers);
    run(&mut s, "edit.redo", json!({}));
    assert!(!exists(&s, a));
}

/// Flattening a document for export in which two objects have the same id (a damaged file)
/// removes both objects and puts one group in their place.
#[test]
fn flattening_objects_that_share_an_id_removes_both() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.node_mut(NodeId(b)).unwrap().id = NodeId(a);
    let flat = crate::cmd::flatten::flatten_document(&doc, &crate::cmd::FlattenOptions::default()).unwrap().unwrap();
    let art = flat.layers[0].children().unwrap();
    assert_eq!(art.len(), 1, "one group where the two objects were");
    assert!(matches!(art[0].kind, NodeKind::Group { .. }) && art[0].id != NodeId(a));
}

#[test]
fn objects_without_transparency_stay_unless_outlined() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let far = rect(&mut s, 120.0, 120.0, 50.0, 50.0, "#00ff00");
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [far]}));
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    // Nothing transparent: nothing happens.
    let steps = s.doc().unwrap().history.undo.len();
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [far, text]}));
    assert_eq!((ids, vector, rasterized, s.doc().unwrap().history.undo.len()), (vec![far, text], 0, 0, steps));
    // The transparent rectangle is flattened; the others keep their ids.
    let (ids, vector, _) = flatten(&mut s, json!({"ids": [a, far, text]}));
    assert_eq!(vector, 1);
    assert!(exists(&s, far) && exists(&s, text) && !exists(&s, a) && ids.contains(&far) && ids.contains(&text));
    // On request, type and strokes are outlined too.
    let (ids, ..) = flatten(&mut s, json!({"ids": [far, text], "textToOutlines": true, "strokesToOutlines": true}));
    assert!(!exists(&s, far) && !exists(&s, text) && ids.len() == 2);
    for id in ids {
        node(&s, id).walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::Text(_)), "type is outlined");
            assert!(c.appearance.stroke().is_none_or(|st| st.paint.is_none()), "strokes are outlined");
        });
    }
}

/// A row of opaque rectangles 1.5 pt apart (closer than twice the antialiasing margin), with a
/// see-through one touching each end: only the two next to a see-through one are flattened, and
/// the document looks the same.
#[test]
fn opaque_art_that_touches_only_opaque_art_stays() {
    let _settings = settings_lock();
    let mut s = session();
    let under = rect(&mut s, 0.0, 50.0, 10.0, 10.0, "#2060c0");
    run(&mut s, "transparency.set", json!({"ids": [under], "opacity": 50}));
    let row: Vec<u64> = (1..15).map(|i| rect(&mut s, 11.5 * f64::from(i), 50.0, 10.0, 10.0, "#e04010")).collect();
    let over = rect(&mut s, 11.5 * 15.0, 50.0, 10.0, 10.0, "#20a040");
    run(&mut s, "transparency.set", json!({"ids": [over], "opacity": 50, "blend": "Multiply"}));
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (ids, vector, rasterized) = flatten(&mut s, json!({}));
    assert_eq!((vector, rasterized), (4, 0), "two groups of two regions each");
    let (ends, kept) = (row[0], row.last().copied().unwrap());
    assert!(!exists(&s, under) && !exists(&s, over) && !exists(&s, ends) && !exists(&s, kept));
    assert!(row[1..row.len() - 1].iter().all(|id| exists(&s, *id) && ids.contains(id)), "the rest of the row stays");
    assert_eq!(ids.len(), row.len() - 2 + 2);
    let diff = changed(&before, &picture(&s));
    assert!(diff == 0.0, "{:.2}% of the pixels changed", diff * 100.0);
}

/// Opaque art between a see-through object's group and the top of that group, painting over a
/// member, joins the group (along a chain too), so it still paints over it; opaque art under the
/// group stays.
#[test]
fn opaque_art_the_group_would_move_under_joins_it() {
    let _settings = settings_lock();
    let mut s = session();
    let d = rect(&mut s, 40.0, 80.0, 25.0, 40.0, "#f0d000");
    let a = rect(&mut s, 60.0, 50.0, 45.0, 40.0, "#e01010");
    let b = rect(&mut s, 20.0, 20.0, 45.0, 35.0, "#10a010");
    let c = rect(&mut s, 0.0, 0.0, 25.0, 25.0, "#1010e0");
    let t = rect(&mut s, 100.0, 50.0, 40.0, 40.0, "#000000");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let before = picture(&s);
    let (ids, ..) = flatten(&mut s, json!({"ids": [d, a, b, c, t]}));
    assert!(exists(&s, d) && ids.contains(&d), "the art under the group stays");
    assert!([a, b, c, t].iter().all(|id| !exists(&s, *id)), "the others are flattened together");
    // Where B paints over A, and C over B, they still do.
    for p in [Point::new(62.5, 52.5), Point::new(22.5, 22.5), Point::new(62.5, 85.5), Point::new(102.5, 70.5)] {
        assert_eq!(pixel(&picture(&s), p), pixel(&before, p), "at {p:?}");
    }
    assert!(changed(&before, &picture(&s)) == 0.0);
}

#[test]
fn outlined_type_keeps_its_underline() {
    let _settings = settings_lock();
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    run(&mut s, "text.setFormat", json!({"ids": [text], "underline": true}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [text], "textToOutlines": true}));
    // "Hi" has no ink below its baseline (y 150): the outlines reach the bar under it.
    let b = node(&s, ids[0]).geometric_bounds().unwrap();
    assert!(b.y1 > 151.0, "{b:?}");
}

/// Flattening transparent type that runs over several lines gives a group per line, each holding
/// that line's regions (#5252).
#[test]
fn flattening_multiline_transparent_text_gives_one_group_per_line() {
    let _settings = settings_lock();
    let mut s = session();
    let text =
        run(&mut s, "text.create", json!({"x": 10, "y": 40, "text": "First line\nSecond line\nThird line", "size": 24}))["id"].as_u64().unwrap();
    run(&mut s, "transparency.set", json!({"ids": [text], "opacity": 50}));
    let NodeKind::Text(t) = &node(&s, text).kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let baselines: Vec<f64> = layout.baselines().iter().map(|(a, _)| (t.xf * *a).y).collect();
    assert_eq!(baselines.len(), 3, "{baselines:?}");
    let before = picture(&s);
    let (ids, vector, _) = flatten(&mut s, json!({"ids": [text]}));
    assert_eq!(ids.len(), 1);
    assert!(vector > 0);
    let g = node(&s, ids[0]);
    let lines: Vec<&std::sync::Arc<Node>> = g.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Group { .. })).collect();
    assert_eq!(lines.len(), 3, "expected one group per line, got {} children", g.children().unwrap().len());
    for (line, y) in lines.iter().zip(&baselines) {
        let b = line.geometric_bounds().unwrap();
        assert!(b.y0 > y - 24.0 && b.y1 < y + 10.0, "line at baseline {y} has bounds {b:?}");
        assert_regions_match(&s, &before, line.id.0, 2, "line");
    }
}

#[test]
fn outlined_type_keeps_its_gradient_on_the_outlines_its_transform_effect_moves() {
    let _settings = settings_lock();
    // "IIII" at 80 pt with its baseline at (x, y), its characters filled with a red-to-blue gradient
    // that runs left to right, with a Transform effect of `params` if any.
    let typed = |x: f64, y: f64, params: Option<Value>| {
        let mut s = session();
        let t = run(&mut s, "text.create", json!({"x": x, "y": y, "text": "IIII", "size": 80}))["id"].as_u64().unwrap();
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [t], "gradient": {"kind": "linear", "stops": stops}}));
        if let Some(params) = params {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": params, "ids": [t], "item": null}));
        }
        (s, t)
    };
    let mut diffs = vec![];
    // The effect moves the type 30 pt right (along the gradient) or 20 pt down (across it). Type
    // laid out at the moved baseline is the reference.
    for (dx, dy) in [(30.0, 0.0), (0.0, 20.0)] {
        let reference = picture(&typed(10.0 + dx, 150.0 + dy, None).0);
        let (mut s, t) = typed(10.0, 150.0, Some(json!({"moveH": dx, "moveV": dy})));
        flatten(&mut s, json!({"ids": [t], "textToOutlines": true}));
        diffs.push(changed(&picture(&s), &reference));
        // The outlines draw the same after the document is saved and opened again.
        let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
        diffs.push(changed(&Renderer::new().render_region(&back, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true), &reference));
    }
    assert!(diffs.iter().all(|&d| d < 0.0002), "shares of the pixels that changed: {diffs:?}");
}

/// Random in a Transform effect takes its seed from the object's id. Each of [`random_transforms`]'
/// objects at 50% opacity draws as the canvas drew it with its geometry effects baked, as Flatten
/// Transparency bakes them first, and after Flatten Transparency, within the seams between its
/// regions (the same objects without Random change 1.4% to 2.3% of the pixels).
#[test]
fn flattened_art_keeps_the_random_transforms_the_canvas_drew() {
    let _settings = settings_lock();
    let mut diffs = vec![];
    for case in RANDOM_CASES {
        let mut s = session();
        let id = random_transforms(&mut s, case);
        run(&mut s, "transparency.set", json!({"ids": [id.0], "opacity": 50}));
        let before = picture(&s);
        let baked = vectorcraft_render::effects::bake_document(&s.doc().unwrap().doc).unwrap();
        let baked = Renderer::new().render_region(&baked, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        flatten(&mut s, json!({"ids": [id.0]}));
        diffs.push((case, changed(&before, &baked), changed(&before, &picture(&s))));
    }
    assert!(diffs.iter().all(|&(_, baked, flat)| baked == 0.0 && flat < 0.03), "shares of the pixels that changed: {diffs:?}");
}

#[test]
fn preserve_alpha_composites_over_nothing() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let before = picture(&s);
    let (ids, ..) = flatten(&mut s, json!({"ids": [a], "preserveAlpha": true}));
    let r = &regions(&s, ids[0])[0];
    assert_eq!((r.opacity, r.appearance.fill_paint()), (0.5, Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    assert_regions_match(&s, &before, ids[0], 1, "preserve alpha");
    // Over white by default: opaque pink.
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [a]}));
    let r = &regions(&s, ids[0])[0];
    assert_eq!((r.opacity, shown(r)), (1.0, [255, 128, 128]));
}

#[test]
fn single_paints_keep_their_colour_and_overprint() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    run(&mut s, "paint.setFill", json!({"ids": [a], "color": {"c": 0, "m": 100, "y": 50, "k": 0}}));
    run(&mut s, "object.setOverprint", json!({"ids": [a], "fill": true}));
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let cmyk_region = |s: &Session, ids: &[u64]| regions(s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(30.0, 30.0)) != 0).unwrap();
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b]}));
    let r = cmyk_region(&s, &ids);
    let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!() };
    assert!(matches!(f.paint.color(), Some(Color::Cmyk { .. })) && f.overprint, "{:?}", f);
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b], "preserveOverprints": false}));
    let r = cmyk_region(&s, &ids);
    let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!() };
    assert!(matches!(f.paint.color(), Some(Color::Rgb { .. })) && !f.overprint);
}

#[test]
fn options_come_from_presets_and_params() {
    let _settings = settings_lock();
    use crate::cmd::FlattenOptions;
    let high = FlattenOptions::preset("High Resolution").unwrap();
    assert_eq!((high.balance, high.line_art_ppi, high.clip_complex_regions), (100.0, 1200.0, true));
    assert_eq!(FlattenOptions::default(), FlattenOptions::preset("medium").unwrap());
    assert_ne!(FlattenOptions::preset("low"), FlattenOptions::preset("medium"));
    let o = FlattenOptions::from_params(&json!({"preset": "low", "balance": 40, "options": {"antiAlias": false}})).unwrap();
    assert_eq!((o.balance, o.gradient_ppi, o.anti_alias), (40.0, 150.0, false));
    for bad in [json!({"preset": "ultra"}), json!({"balance": 120}), json!({"lineArtPpi": 0}), json!({"balance": "lots"})] {
        assert!(FlattenOptions::from_params(&bad).is_err(), "{bad}");
    }
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    assert!(s.execute("object.flattenTransparency", &json!({"ids": [a], "balance": -1})).is_err());
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("object.flattenTransparency", &json!({})).is_err(), "nothing to flatten");
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [a], "preset": "high"}));
    assert_eq!(r["options"]["lineArtPpi"], 1200.0);
}

#[test]
fn a_mixed_scene_looks_the_same_flattened() {
    let _settings = settings_lock();
    for preset in FlattenPresets::ALL {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffcc00");
        let r = rect(&mut s, 30.0, 30.0, 80.0, 80.0, "#3355cc");
        run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [r]}));
        run(&mut s, "stroke.set", json!({"weight": 8, "ids": [r]}));
        run(&mut s, "transparency.set", json!({"ids": [r], "opacity": 60}));
        let t = run(&mut s, "text.create", json!({"x": 40, "y": 170, "text": "Hi", "size": 48, "color": "#e01010"}))["id"].clone();
        run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 70, "blend": "Multiply"}));
        let e = run(&mut s, "shape.ellipse", json!({"x": 120, "y": 40, "width": 60, "height": 60}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [e]}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [e]}));
        let m = rect(&mut s, 130.0, 130.0, 40.0, 40.0, "#8040c0");
        run(&mut s, "transparency.set", json!({"ids": [m], "opacity": 50}));
        run(&mut s, "select.set", json!({"ids": [m]}));
        let sym = run(&mut s, "symbol.new", json!({"name": "Half"}))["id"].as_u64().unwrap();
        assert!(matches!(node(&s, sym).kind, NodeKind::SymbolInstance { .. }));
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({"preset": preset, "lineArtPpi": 216, "gradientPpi": 144}));
        assert!(ids.len() == 1 && rasterized == 1, "{preset}: the shadow is rasterized ({ids:?}, {rasterized})");
        assert!(preset == "low" || vector > 4, "{preset}: {vector} regions");
        let mut kinds = vec![];
        node(&s, ids[0]).walk(&mut |c| kinds.push(c.kind_label()));
        assert!(!kinds.iter().any(|k| ["Type", "Symbol"].contains(k)), "{preset}: {kinds:?}");
        let diff = changed(&before, &picture(&s));
        assert!(diff < 0.03, "{preset}: {:.1}% of the pixels changed", diff * 100.0);
    }
}

struct FlattenPresets;
impl FlattenPresets {
    const ALL: [&'static str; 3] = crate::cmd::FlattenOptions::PRESETS;
}

#[test]
fn opacity_masks_are_rasterized_with_their_look() {
    let _settings = settings_lock();
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
    let a = rect(&mut s, 20.0, 20.0, 160.0, 160.0, "#d02060");
    let m = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [m], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}),
    );
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [a, m]}));
    assert!(node(&s, a).extras().mask.is_some());
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"lineArtPpi": 144}));
    assert_eq!((ids.len(), rasterized), (1, 1));
    let mut masks = 0;
    node(&s, ids[0]).walk(&mut |c| masks += c.extras().mask.is_some() as usize);
    assert_eq!(masks, 0, "no transparency is left");
    assert!(changed(&before, &picture(&s)) < 0.02);
}

/// Groups that would exceed the region cap are rasterized whole instead: krilla's DICT_LEN (4095)
/// limits how many XObject names one page can have.
#[test]
fn region_cap_prevents_too_many_regions() {
    use crate::cmd::FlattenOptions;
    let _settings = settings_lock();
    let mut s = session();
    for i in 0..100 {
        let x = (i % 10) as f64 * 20.0;
        let y = (i / 10) as f64 * 20.0;
        rect(&mut s, x, y, 15.0, 15.0, if i % 2 == 0 { "#ff0000" } else { "#0000ff" });
    }
    run(&mut s, "select.all", json!({}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    let (_, vector, _) = flatten(&mut s, json!({"balance": 100}));
    assert!(vector as usize <= FlattenOptions::REGION_CAP, "vector regions {} should not exceed cap {}", vector, FlattenOptions::REGION_CAP);
}

/// Over-cap groups (rasterized whole) with no_transparency set must be opaque: they get a clip
/// (the group outline) so render_raster sets no_alpha.
#[test]
fn over_cap_groups_for_no_transparency_are_opaque() {
    let _settings = settings_lock();
    let mut s = session();
    // Create many overlapping shapes to exceed REGION_CAP.
    for i in 0..150 {
        let x = (i % 15) as f64 * 12.0;
        let y = (i / 15) as f64 * 18.0;
        rect(&mut s, x, y, 20.0, 25.0, if i % 2 == 0 { "#ff0000" } else { "#0000ff" });
    }
    // Add a semi-transparent image in the middle.
    let alpha_png = {
        let img = image::RgbaImage::from_pixel(10, 10, image::Rgba([128, 64, 32, 180]));
        let mut out = std::io::Cursor::new(vec![]);
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    run(&mut s, "file.place", json!({"name": "alpha.png", "dataBase64": vectorcraft_format::base64_encode(&alpha_png), "at": [80, 80]}));
    run(&mut s, "select.all", json!({}));
    run(&mut s, "transparency.set", json!({"opacity": 90}));
    // Flatten with no_transparency (simulating PDF/X-1a).
    let (ids, _, rasterized) = flatten(&mut s, json!({"balance": 100, "noTransparency": true}));
    assert!(rasterized >= 1, "should rasterize the over-cap group");
    // The rasterized image must be opaque (no shows_transparency).
    for id in ids {
        let n = node(&s, id);
        assert!(!n.shows_transparency(), "flattened group {id} should be opaque");
    }
}

/// Multiple overlapping transparent groups at the layer level must all be flattened for
/// no-transparency output.
#[test]
fn multi_group_flattens_all_for_no_transparency() {
    let _settings = settings_lock();
    let mut s = session();
    // Create multiple separate groups of overlapping transparent shapes.
    for group_idx in 0..3 {
        let base_x = group_idx as f64 * 60.0;
        // Create overlapping transparent shapes.
        for i in 0..6 {
            let x = base_x + (i % 3) as f64 * 12.0;
            let y = (i / 3) as f64 * 12.0 + 10.0;
            let id = rect(&mut s, x, y, 20.0, 20.0, if i % 2 == 0 { "#ff0000" } else { "#00ff00" });
            run(&mut s, "select.set", json!({"ids": [id]}));
            run(&mut s, "transparency.set", json!({"opacity": 50 + group_idx * 10, "blendMode": "multiply"}));
        }
    }
    run(&mut s, "select.all", json!({}));
    // Flatten with no_transparency.
    let (ids, _, _) = flatten(&mut s, json!({"noTransparency": true}));
    // No node should show transparency after flattening.
    for id in ids {
        let n = node(&s, id);
        assert!(!n.shows_transparency(), "flattened group {id} should be opaque");
    }
}

/// An over-cap group with shapes of opposite winding must not punch holes in the flattened result.
/// The clip should be a proper union, not concatenated subpaths that cancel under nonzero fill.
#[test]
fn over_cap_union_clip_covers_opposite_winding_shapes() {
    let _settings = settings_lock();
    let mut s = session();
    // Create a large outer square.
    let outer_id = rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#00ff00");
    // Create a smaller inner square with opposite winding by reversing its path.
    let inner_id = rect(&mut s, 50.0, 50.0, 100.0, 100.0, "#ff0000");
    // Reverse the inner path to create opposite winding.
    run(&mut s, "path.reverse", json!({"ids": [inner_id]}));
    // Apply transparency to both shapes.
    run(&mut s, "transparency.set", json!({"ids": [outer_id], "opacity": 80}));
    run(&mut s, "transparency.set", json!({"ids": [inner_id], "opacity": 80, "blendMode": "multiply"}));
    // Flatten with no_transparency and balance=0 to force over-cap rasterization.
    run(&mut s, "select.all", json!({}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"balance": 0, "noTransparency": true}));
    assert!(rasterized >= 1, "should have rasterized the group");
    // The flattened image must be opaque.
    for id in ids {
        let n = node(&s, id);
        assert!(!n.shows_transparency(), "flattened node {id} should be opaque");
    }
    // Verify via the image: the inner square area should NOT be white (no hole).
    // Export as PNG and check center pixel.
    let png = run(&mut s, "document.export", json!({"format": "png", "ppi": 72}));
    let data = vectorcraft_format::base64_decode(png["dataBase64"].as_str().unwrap()).unwrap();
    let img = image::load_from_memory(&data).unwrap().into_rgba8();
    // Check center of inner square (100, 100 in a 200x200 doc).
    let (cx, cy) = (100, 100);
    let pixel = img.get_pixel(cx, cy);
    // The pixel should NOT be white/near-white (would indicate a hole).
    let is_white = pixel.0[0] > 240 && pixel.0[1] > 240 && pixel.0[2] > 240;
    assert!(!is_white, "center pixel should not be white (hole in clip): {:?}", pixel.0);
    // And should have some color (not transparent).
    assert!(pixel.0[3] > 200, "center pixel should be opaque: alpha={}", pixel.0[3]);
}

// --- Spot ink preservation tests ---

/// Helper to create a CMYK document with a spot swatch.
fn cmyk_session_with_spot(spot_name: &str, cmyk: [f32; 4]) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    // Add a spot swatch using swatch.new.
    s.execute(
        "swatch.new",
        &json!({
            "name": spot_name,
            "spot": true,
            "color": {"c": cmyk[0], "m": cmyk[1], "y": cmyk[2], "k": cmyk[3]}
        }),
    )
    .unwrap();
    s
}

/// A spot-filled shape under a transparent overlay gets a spot tint image in the flattened result.
/// The colorize mechanism ensures the PDF exporter writes it in a Separation colorspace.
#[test]
fn spot_under_transparent_overlay_creates_spot_image() {
    let _settings = settings_lock();
    let mut s = cmyk_session_with_spot("Gold", [0.0, 0.2, 0.8, 0.1]);

    // Create a spot-filled rectangle.
    let spot_id = run(&mut s, "shape.rectangle", json!({"x": 20.0, "y": 20.0, "width": 60.0, "height": 60.0}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [spot_id], "swatch": "Gold"}));
    run(&mut s, "paint.setStroke", json!({"ids": [spot_id], "none": true}));

    // Create a semi-transparent overlay above it.
    let overlay_id = run(&mut s, "shape.rectangle", json!({"x": 40.0, "y": 40.0, "width": 60.0, "height": 60.0}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [overlay_id], "color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"ids": [overlay_id], "none": true}));
    run(&mut s, "transparency.set", json!({"ids": [overlay_id], "opacity": 50}));

    run(&mut s, "select.all", json!({}));

    // Use flatten_document directly with proper no_transparency option.
    // The JSON command doesn't expose no_transparency - it's set internally for PDF/X export.
    let doc = &s.doc().unwrap().doc;
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    options.balance = 0.0;
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();

    // Verify spot images are created by checking for colorized images.
    let mut total_images = 0;
    let mut colorized_images = 0;
    flat.walk(|c| {
        if let NodeKind::Image(_) = &c.kind {
            total_images += 1;
            if c.extras().colorize.is_some() {
                colorized_images += 1;
            }
        }
    });
    // With no_transparency and clipComplexRegions, we should get spot tint images.
    assert!(total_images >= 1, "should have at least one image in flattened result, got {}", total_images);
    assert!(colorized_images >= 1, "should have colorized spot image(s), got {} colorized of {} total", colorized_images, total_images);
}

/// A spot with multiply blend and partial opacity over process colors creates a spot tint image.
/// The opacity ensures flattening is required.
#[test]
fn spot_multiply_blend_creates_spot_image() {
    let _settings = settings_lock();
    let mut s = cmyk_session_with_spot("Silver", [0.1, 0.1, 0.1, 0.3]);

    // Create a cyan base rectangle with some opacity to trigger flattening.
    let base_id = run(&mut s, "shape.rectangle", json!({"x": 20.0, "y": 20.0, "width": 80.0, "height": 80.0}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [base_id], "color": {"c": 1.0, "m": 0.0, "y": 0.0, "k": 0.0}}));
    run(&mut s, "paint.setStroke", json!({"ids": [base_id], "none": true}));
    run(&mut s, "transparency.set", json!({"ids": [base_id], "opacity": 90}));

    // Create a spot-filled rectangle with multiply blend overlapping the base.
    let spot_id = run(&mut s, "shape.rectangle", json!({"x": 40.0, "y": 40.0, "width": 80.0, "height": 80.0}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [spot_id], "swatch": "Silver"}));
    run(&mut s, "paint.setStroke", json!({"ids": [spot_id], "none": true}));
    run(&mut s, "transparency.set", json!({"ids": [spot_id], "blendMode": "multiply", "opacity": 80}));

    run(&mut s, "select.all", json!({}));

    // Use flatten_document directly with proper no_transparency option.
    let doc = &s.doc().unwrap().doc;
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    options.balance = 0.0;
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();

    // Count total images and colorized images in the output.
    let mut total_images = 0;
    let mut colorized_images = 0;
    flat.walk(|c| {
        if let NodeKind::Image(_) = &c.kind {
            total_images += 1;
            if c.extras().colorize.is_some() {
                colorized_images += 1;
            }
        }
    });
    assert!(total_images >= 1, "should have at least one image in flattened result");
    assert!(colorized_images >= 1, "should have colorized spot image(s), got {} colorized of {} total", colorized_images, total_images);
}

/// Two overlapping spots with opacity each get their own spot tint image.
#[test]
fn two_spots_overlapping_with_opacity_create_separate_images() {
    let _settings = settings_lock();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();

    // Add two spot swatches using swatch.new.
    s.execute(
        "swatch.new",
        &json!({
            "name": "PantoneRed",
            "spot": true,
            "color": {"c": 0.0, "m": 1.0, "y": 1.0, "k": 0.0}
        }),
    )
    .unwrap();
    s.execute(
        "swatch.new",
        &json!({
            "name": "PantoneBlue",
            "spot": true,
            "color": {"c": 1.0, "m": 0.5, "y": 0.0, "k": 0.0}
        }),
    )
    .unwrap();

    // Create two overlapping spot rectangles with opacity.
    let red_id = run(&mut s, "shape.rectangle", json!({"x": 20.0, "y": 20.0, "width": 80.0, "height": 80.0}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [red_id], "swatch": "PantoneRed"}));
    run(&mut s, "paint.setStroke", json!({"ids": [red_id], "none": true}));
    run(&mut s, "transparency.set", json!({"ids": [red_id], "opacity": 70}));

    let blue_id = run(&mut s, "shape.rectangle", json!({"x": 60.0, "y": 60.0, "width": 80.0, "height": 80.0}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"ids": [blue_id], "swatch": "PantoneBlue"}));
    run(&mut s, "paint.setStroke", json!({"ids": [blue_id], "none": true}));
    run(&mut s, "transparency.set", json!({"ids": [blue_id], "opacity": 70}));

    run(&mut s, "select.all", json!({}));
    let _before = picture(&s);

    // Use flatten_document directly with proper no_transparency option.
    let doc = &s.doc().unwrap().doc;
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    options.balance = 0.0;
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();

    // Count colorized images - should have one for each spot ink used.
    let mut spot_names = std::collections::HashSet::new();
    flat.walk(|c| {
        if let NodeKind::Image(_) = &c.kind {
            if let Some(paint) = c.extras().colorize.as_deref() {
                if let Paint::Solid { swatch: Some(name), .. } = paint {
                    spot_names.insert(name.clone());
                }
            }
        }
    });
    assert!(spot_names.len() >= 2, "should have spot images for both inks: {:?}", spot_names);
}
