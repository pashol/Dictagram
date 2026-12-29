//! A tiny software renderer: shapes by tiny-skia, text (Persian too) by cosmic-text, sent to X11.
use cosmic_text::{Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use tiny_skia::{FillRule, LineCap, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

pub type Rgba = [u8; 4];
/// x, y, width, height in pixels.
pub type Area = [f32; 4];

pub fn inside(a: Area, x: f32, y: f32) -> bool {
    x >= a[0] && y >= a[1] && x < a[0] + a[2] && y < a[1] + a[3]
}

fn paint(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

fn rounded(a: Area, r: f32) -> Option<Path> {
    let [x, y, w, h] = a;
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * 0.448; // control points of a quarter circle
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish()
}

pub fn fill_path(pix: &mut Pixmap, path: Option<Path>, c: Rgba) {
    if let Some(p) = path {
        pix.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_path(pix: &mut Pixmap, path: Option<Path>, c: Rgba, width: f32) {
    if let Some(p) = path {
        let stroke = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
        pix.stroke_path(&p, &paint(c), &stroke, Transform::identity(), None);
    }
}

pub fn fill(pix: &mut Pixmap, a: Area, r: f32, c: Rgba) {
    fill_path(pix, rounded(a, r), c);
}

pub fn outline(pix: &mut Pixmap, a: Area, r: f32, c: Rgba, width: f32) {
    stroke_path(pix, rounded(a, r), c, width);
}

/// What is selected in the window is cut from the app icon: the disc's blues from top to
/// bottom, and its rim lit from the upper left (see mark.rs).
pub fn face(pix: &mut Pixmap, a: Area, r: f32, s: f32, opacity: f32) {
    use tiny_skia::{GradientStop, LinearGradient, Point, SpreadMode};
    use crate::mark::{BLUE, DEEP};
    let [x, y, w, h] = a;
    let fade = |alpha: u8| (alpha as f32 * opacity.clamp(0.0, 1.0)) as u8;
    let stop = |at, c: [u8; 3], alpha| GradientStop::new(at, tiny_skia::Color::from_rgba8(c[0], c[1], c[2], fade(alpha)));
    let run = |from: (f32, f32), to: (f32, f32), stops| {
        let (from, to) = (Point::from_xy(from.0, from.1), Point::from_xy(to.0, to.1));
        LinearGradient::new(from, to, stops, SpreadMode::Pad, Transform::identity())
    };
    let width = s.max(1.0);
    let lean = 0.19 * h;
    let inset = [x + width / 2.0, y + width / 2.0, w - width, h - width];
    let (Some(shape), Some(rim)) = (rounded(a, r), rounded(inset, r - width / 2.0)) else { return };
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    if let Some(shader) = run((x, y), (x, y + h), vec![stop(0.0, BLUE, 255), stop(1.0, DEEP, 255)]) {
        paint.shader = shader;
        pix.fill_path(&shape, &paint, FillRule::Winding, Transform::identity(), None);
    }
    let light = vec![stop(0.0, [255; 3], 140), stop(0.5, [255; 3], 0), stop(1.0, [0, 55, 85], 110)];
    if let Some(shader) = run((x + w / 2.0 - lean, y), (x + w / 2.0 + lean, y + h), light) {
        paint.shader = shader;
        pix.stroke_path(&rim, &paint, &Stroke { width, ..Stroke::default() }, Transform::identity(), None);
    }
}

/// Light falling on a raised piece from above.
pub fn toplight(pix: &mut Pixmap, a: Area, r: f32, alpha: u8) {
    use tiny_skia::{GradientStop, LinearGradient, Point, SpreadMode};
    let stop = |at, alpha| GradientStop::new(at, tiny_skia::Color::from_rgba8(255, 255, 255, alpha));
    let Some(shape) = rounded(a, r) else { return };
    let (from, to) = (Point::from_xy(a[0], a[1]), Point::from_xy(a[0], a[1] + a[3]));
    if let Some(shader) = LinearGradient::new(from, to, vec![stop(0.0, alpha), stop(0.55, 0)], SpreadMode::Pad, Transform::identity()) {
        pix.fill_path(&shape, &Paint { shader, anti_alias: true, ..Paint::default() }, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn disc(pix: &mut Pixmap, x: f32, y: f32, r: f32, c: Rgba) {
    fill_path(pix, PathBuilder::from_circle(x, y, r), c);
}

pub fn ring(pix: &mut Pixmap, x: f32, y: f32, r: f32, c: Rgba, width: f32) {
    stroke_path(pix, PathBuilder::from_circle(x, y, r), c, width);
}

pub fn line(pix: &mut Pixmap, from: (f32, f32), to: (f32, f32), c: Rgba, width: f32) {
    let mut p = PathBuilder::new();
    p.move_to(from.0, from.1);
    p.line_to(to.0, to.1);
    stroke_path(pix, p.finish(), c, width);
}

pub fn polygon(pix: &mut Pixmap, points: &[(f32, f32)], c: Rgba) {
    let mut p = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) }
    }
    p.close();
    fill_path(pix, p.finish(), c);
}

/// What a laid-out line depends on: text, size, width, colour, bold, alignment.
type Line = (String, u32, u32, Rgba, bool, u8);

pub struct Painter {
    fonts: FontSystem,
    cache: SwashCache,
    /// Lines already laid out. The settings window asks for the same ones every frame.
    laid: std::collections::HashMap<Line, Block>,
    /// What `fit` has already cut to size.
    cut: std::collections::HashMap<(String, u32, u32), String>,
}

pub struct Block {
    buffer: Buffer,
    pub width: f32,
    pub height: f32,
}

impl Painter {
    pub fn new() -> Painter {
        let mut fonts = FontSystem::new();
        fonts.db_mut().load_font_data(include_bytes!("../assets/telegram/Roboto-Regular.ttf").to_vec());
        fonts.db_mut().load_font_data(include_bytes!("../assets/telegram/rmedium.ttf").to_vec());
        Painter { fonts, cache: SwashCache::new(), laid: Default::default(), cut: Default::default() }
    }

    /// Lays out runs of (text, colour), wrapped at `width`.
    pub fn rich(&mut self, spans: &[(String, Rgba)], size: f32, width: f32, bold: bool, align: Option<Align>) -> Block {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, (size * 1.5).round()));
        buffer.set_size(Some(width), None);
        let base = Attrs::new().family(Family::Name("Roboto")).weight(if bold { Weight::MEDIUM } else { Weight::NORMAL });
        buffer.set_rich_text(spans.iter().map(|(t, c)| (t.as_str(), base.clone().color(Color::rgba(c[0], c[1], c[2], c[3])))), &base, Shaping::Advanced, align);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let (mut w, mut h) = (0f32, 0f32);
        for run in buffer.layout_runs() {
            w = w.max(run.line_w);
            h = h.max(run.line_top + run.line_height);
        }
        Block { buffer, width: w, height: h }
    }

    /// One small symbol, centred on (cx, cy). The codes are those of the Windows icon font
    /// the layout was made for.
    pub fn glyph(&mut self, pix: &mut Pixmap, g: char, cx: f32, cy: f32, size: f32, c: Rgba) {
        crate::icons::draw(pix, g, cx, cy, size, c);
    }

    fn keep(&mut self, key: Line, block: Block) {
        if self.laid.len() >= 500 {
            self.laid.clear(); // text that has since changed or scrolled away
        }
        self.laid.insert(key, block);
    }

    /// `t` cut to a single line of this width, ending in an ellipsis if it had to be.
    pub fn fit(&mut self, t: &str, width: f32, size: f32) -> String {
        let key = (t.to_string(), width.to_bits(), size.to_bits());
        if let Some(known) = self.cut.get(&key) {
            return known.clone();
        }
        let (mut keep, mut out) = (t.chars().count(), t.to_string());
        while keep > 4 && self.rich(&[(out.clone(), [255; 4])], size, width, false, None).height > size * 1.9 {
            keep = keep * 9 / 10;
            out = format!("{}\u{2026}", t.chars().take(keep).collect::<String>().trim_end());
        }
        if self.cut.len() >= 500 {
            self.cut.clear();
        }
        self.cut.insert(key, out.clone());
        out
    }

    /// Like `rich`, with its own line height; each run's index rides along on its glyphs for `put_fx`.
    pub fn lines(&mut self, spans: &[(String, Rgba)], size: f32, line: f32, width: f32) -> Block {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, line.round()));
        buffer.set_size(Some(width), None);
        let base = Attrs::new().family(Family::Name("Roboto"));
        buffer.set_rich_text(spans.iter().enumerate().map(|(i, (t, _))| (t.as_str(), base.clone().metadata(i))), &base, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let (mut w, mut h) = (0f32, 0f32);
        for run in buffer.layout_runs() {
            w = w.max(run.line_w);
            h = h.max(run.line_top + run.line_height);
        }
        Block { buffer, width: w, height: h }
    }

    /// Where run `index` landed, relative to the block's corner (its first line if it wraps).
    pub fn place(block: &Block, index: usize) -> Option<Area> {
        block.buffer.layout_runs().find_map(|run| {
            let (l, r) = run.glyphs.iter().filter(|g| g.metadata == index)
                .fold((f32::MAX, f32::MIN), |(l, r), g| (l.min(g.x), r.max(g.x + g.w)));
            (r > l).then_some([l, run.line_top, r - l, run.line_height])
        })
    }

    /// Draws a block from `lines` glyph by glyph. `colour` paints a pixel of run `i` at screen column x;
    /// `scale` grows a run around its own middle, so joined scripts stay joined.
    #[allow(clippy::too_many_arguments)]
    pub fn put_fx(&mut self, pix: &mut Pixmap, block: &Block, x: f32, y: f32, top: f32, bottom: f32,
        colour: &dyn Fn(usize, f32) -> Rgba, scale: &dyn Fn(usize) -> f32) {
        let (w, h) = (pix.width() as i32, pix.height() as i32);
        let scrolled = y < top;
        let (top, bottom) = ((top as i32).max(0), (bottom as i32).min(h));
        let data = pix.data_mut();
        for run in block.buffer.layout_runs() {
            let fade = if scrolled { (run.line_height as u32).max(1) } else { 0 };
            let base = y + run.line_y;
            for word in run.glyphs.chunk_by(|a, b| a.metadata == b.metadata) {
                let index = word[0].metadata;
                let (l, r) = word.iter().fold((f32::MAX, f32::MIN), |(l, r), g| (l.min(g.x), r.max(g.x + g.w)));
                let k = (scale(index) * 32.0).round() / 32.0;
                let pivot = (x + (l + r) / 2.0, base - run.line_height * 0.3);
                let offset = (x * k + pivot.0 * (1.0 - k), base * k + pivot.1 * (1.0 - k));
                for glyph in word {
                    let at = glyph.physical(offset, k);
                    self.cache.with_pixels(&mut self.fonts, at.cache_key, Color::rgb(255, 255, 255), |gx, gy, c| {
                        let (px, py) = (at.x + gx, at.y + gy);
                        if px < 0 || px >= w || py < top || py >= bottom { return; }
                        let paint = colour(index, px as f32);
                        if [paint[0], paint[1], paint[2]] == [BLANK[0], BLANK[1], BLANK[2]] { return; }
                        let mut a = c.a() as u32 * paint[3] as u32 / 255;
                        if fade > 0 { a = a * ((py - top) as u32).min(fade) / fade; }
                        if a == 0 { return; }
                        let i = ((py * w + px) * 4) as usize;
                        for (n, s) in [paint[0], paint[1], paint[2], 255].into_iter().enumerate() {
                            data[i + n] = ((s as u32 * a + data[i + n] as u32 * (255 - a)) / 255) as u8;
                        }
                    });
                }
            }
        }
    }

    /// Draws a block at (x, y), only between the rows `top` and `bottom`.
    pub fn put(&mut self, pix: &mut Pixmap, block: &mut Block, x: f32, y: f32, top: f32, bottom: f32) {
        let (w, h) = (pix.width() as i32, pix.height() as i32);
        let (top, bottom) = ((top as i32).max(0), (bottom as i32).min(h));
        let (x, y) = (x.round() as i32, y.round() as i32);
        let data = pix.data_mut();
        block.buffer.draw(&mut self.fonts, &mut self.cache, Color::rgb(255, 255, 255), |gx, gy, gw, gh, c| {
            let a = c.a() as u32;
            if a == 0 || [c.r(), c.g(), c.b()] == [BLANK[0], BLANK[1], BLANK[2]] {
                return;
            }
            for py in (y + gy)..(y + gy + gh as i32) {
                for px in (x + gx)..(x + gx + gw as i32) {
                    if px < 0 || px >= w || py < top || py >= bottom {
                        continue;
                    }
                    let i = ((py * w + px) * 4) as usize;
                    for (k, s) in [c.r(), c.g(), c.b(), 255].into_iter().enumerate() {
                        data[i + k] = ((s as u32 * a + data[i + k] as u32 * (255 - a)) / 255) as u8;
                    }
                }
            }
        });
    }

    /// One block of text in one colour; returns its width and height.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, pix: &mut Pixmap, text: &str, x: f32, y: f32, width: f32, size: f32, c: Rgba, bold: bool, align: Option<Align>) -> (f32, f32) {
        let key: Line = (text.to_string(), size.to_bits(), width.to_bits(), c, bold, align.map_or(0, |a| a as u8 + 1));
        let mut b = match self.laid.remove(&key) {
            Some(b) => b,
            None => self.rich(&[(text.to_string(), c)], size, width, bold, align),
        };
        let bottom = pix.height() as f32;
        self.put(pix, &mut b, x, y, 0.0, bottom);
        let measured = (b.width, b.height);
        self.keep(key, b);
        measured
    }
}

/// An outline whose colour runs across the shape along `angle` (radians).
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub fn sheen(pix: &mut Pixmap, a: Area, r: f32, from: Rgba, to: Rgba, angle: f32, width: f32) {
    use tiny_skia::{GradientStop, LinearGradient, Point, SpreadMode};
    let Some(path) = rounded(a, r) else { return };
    let (cx, cy) = (a[0] + a[2] / 2.0, a[1] + a[3] / 2.0);
    let (dx, dy) = (angle.cos() * a[2] / 2.0, angle.sin() * a[3].max(a[2] / 3.0) / 2.0);
    let stop = |at, c: Rgba| GradientStop::new(at, tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
    let ends = (Point::from_xy(cx - dx, cy - dy), Point::from_xy(cx + dx, cy + dy));
    let Some(shader) = LinearGradient::new(ends.0, ends.1, vec![stop(0.0, from), stop(1.0, to)], SpreadMode::Reflect, Transform::identity()) else { return };
    let paint = Paint { shader, anti_alias: true, ..Paint::default() };
    pix.stroke_path(&path, &paint, &Stroke { width, ..Stroke::default() }, Transform::identity(), None);
}

/// Shows the picture, with its transparency, as the whole of a floating window at (x, y).
pub fn present(window: u32, pix: &Pixmap, x: i32, y: i32, alpha: u8) {
    crate::x::get().present(window, pix, x, y, alpha);
}

/// `src` over `dst` with its corner at (x, y): what `draw_pixmap` does, without its pipeline.
pub fn lay(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (x0, x1) = (x.max(0), (x + sw).min(dw));
    if x0 >= x1 {
        return;
    }
    let n = ((x1 - x0) * 4) as usize;
    let (from, to) = (src.data(), dst.data_mut());
    for row in y.max(0)..(y + sh).min(dh) {
        let at = (((row - y) * sw + (x0 - x)) * 4) as usize;
        let d = ((row * dw + x0) * 4) as usize;
        for (d, s) in to[d..d + n].chunks_exact_mut(4).zip(from[at..at + n].chunks_exact(4)) {
            match s[3] {
                0 => {}
                255 => d.copy_from_slice(s),
                a => {
                    let keep = 255 - a as u32;
                    for k in 0..4 {
                        let v = d[k] as u32 * keep + 128;
                        d[k] = s[k].saturating_add(((v + (v >> 8)) >> 8) as u8);
                    }
                }
            }
        }
    }
}

/// Text in this colour takes its place but is not painted (the blinking caret, off).
pub const BLANK: Rgba = [1, 2, 3, 255];

#[allow(dead_code)]
pub fn stroke_polygon(pix: &mut Pixmap, points: &[(f32, f32)], c: Rgba, width: f32) {
    let mut p = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) }
    }
    p.close();
    stroke_path(pix, p.finish(), c, width);
}

/// What is behind one of our windows: grabbed from the screen, shrunk and softened.
pub struct Backdrop {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    pixels: Vec<[f32; 3]>,
}

const SHRINK: usize = 4;

impl Backdrop {
    /// Grabs a screen rectangle. Call it while the window that will sit there is not on screen.
    pub fn grab(x: i32, y: i32, w: i32, h: i32) -> Option<Backdrop> {
        let (at, bgra) = crate::x::get().grab(x, y, w, h)?;
        Some(Backdrop::new(at.x, at.y, &bgra, at.w as usize, at.h as usize))
    }

    /// From BGRA pixels whose top left corner is at (x, y) on the screen.
    pub fn new(x: i32, y: i32, bgra: &[u8], width: usize, height: usize) -> Backdrop {
        let (w, h) = (width.div_ceil(SHRINK).max(1), height.div_ceil(SHRINK).max(1));
        let mut pixels = vec![[0f32; 3]; w * h];
        for (i, p) in pixels.iter_mut().enumerate() {
            let (cx, cy) = (i % w * SHRINK, i / w * SHRINK);
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for y in cy..(cy + SHRINK).min(height) {
                for x in cx..(cx + SHRINK).min(width) {
                    let at = (y * width + x) * 4;
                    for (k, v) in sum.iter_mut().enumerate() {
                        *v += bgra[at + 2 - k] as u32;
                    }
                    n += 1;
                }
            }
            *p = sum.map(|v| v as f32 / n.max(1) as f32);
        }
        // three box passes each way come close to a Gaussian
        for _ in 0..3 {
            blur(&mut pixels, w, h, 1, w);
            blur(&mut pixels, h, w, w, 1);
        }
        // glass makes colours livelier
        for p in &mut pixels {
            let grey = p[0] * 0.3 + p[1] * 0.59 + p[2] * 0.11;
            *p = p.map(|v| (grey + (v - grey) * 1.4).clamp(0.0, 255.0));
        }
        Backdrop { x, y, w, h, pixels }
    }

    fn at(&self, sx: f32, sy: f32) -> [f32; 3] {
        let fx = ((sx - self.x as f32) / SHRINK as f32 - 0.5).clamp(0.0, self.w as f32 - 1.0);
        let fy = ((sy - self.y as f32) / SHRINK as f32 - 0.5).clamp(0.0, self.h as f32 - 1.0);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let p = |x: usize, y: usize| self.pixels[y * self.w + x];
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bottom = c[k] + (d[k] - c[k]) * tx;
            top + (bottom - top) * ty
        })
    }
}

/// One box blur pass of radius 3 over `lines` lines of `len` pixels.
fn blur(p: &mut [[f32; 3]], len: usize, lines: usize, step: usize, next: usize) {
    const R: usize = 3;
    let mut row = vec![[0f32; 3]; len];
    for line in 0..lines {
        for (i, v) in row.iter_mut().enumerate() {
            *v = p[line * next + i * step];
        }
        for i in 0..len {
            let (a, b) = (i.saturating_sub(R), (i + R).min(len - 1));
            let mut sum = [0f32; 3];
            for v in &row[a..=b] {
                for k in 0..3 {
                    sum[k] += v[k];
                }
            }
            p[line * next + i * step] = sum.map(|v| v / (b - a + 1) as f32);
        }
    }
}

/// Source over destination, premultiplied.
fn over(d: &mut [u8], c: [f32; 3], a: f32) {
    for k in 0..3 {
        d[k] = (c[k] * a + d[k] as f32 * (1.0 - a)).round().min(255.0) as u8;
    }
    d[3] = (255.0 * a + d[3] as f32 * (1.0 - a)).round().min(255.0) as u8;
}

/// The make of one glass surface.
pub struct Glass {
    pub tint: [u8; 3],
    /// How much of the tint covers what is behind (0..1).
    pub body: f32,
    /// Strength of the drop shadow (0..1).
    pub shadow: f32,
}

/// Liquid glass: a rounded slab that shows the softened backdrop, bends it at the rim and catches light.
/// `behind` is the backdrop and the screen position of the picture's top left corner.
pub fn glass(pix: &mut Pixmap, behind: Option<(&Backdrop, f32, f32)>, a: Area, r: f32, look: &Glass, s: f32) {
    let [x, y, w, h] = a;
    let r = r.min(w / 2.0).min(h / 2.0);
    let (cx, cy, hx, hy) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
    // distance to the rim (negative inside), with the parts that give its direction
    let field = |px: f32, py: f32| {
        let (qx, qy) = ((px - cx).abs() - (hx - r), (py - cy).abs() - (hy - r));
        (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r, qx, qy)
    };
    let reach = if look.shadow > 0.0 { 16.0 * s } else { 1.0 };
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let (x0, x1) = (((x - reach).floor() as i32).max(0), ((x + w + reach).ceil() as i32).min(pw));
    let (y0, y1) = (((y - reach).floor() as i32).max(0), ((y + h + reach + 3.0 * s).ceil() as i32).min(ph));
    let data = pix.data_mut();
    for py in y0..y1 {
        for px in x0..x1 {
            let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
            let (d, qx, qy) = field(fx, fy);
            let i = ((py * pw + px) * 4) as usize;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover < 1.0 && look.shadow > 0.0 {
                let fall = field(fx, fy - 3.0 * s).0.max(0.0);
                let shade = look.shadow * (-fall / (5.0 * s)).exp() * (1.0 - cover);
                if shade > 0.004 {
                    over(&mut data[i..i + 4], [0.0; 3], shade);
                }
            }
            if cover <= 0.0 {
                continue;
            }
            let (nx, ny) = if qx > 0.0 && qy > 0.0 {
                let l = qx.hypot(qy);
                (qx / l, qy / l)
            } else if qx > qy {
                (1.0, 0.0)
            } else {
                (0.0, 1.0)
            };
            let (nx, ny) = (nx * (fx - cx).signum(), ny * (fy - cy).signum());
            let depth = -d;
            let rim = (1.0 - depth / (12.0 * s)).clamp(0.0, 1.0);
            let tint = look.tint.map(|v| v as f32);
            let (mut c, solid) = match behind {
                Some((b, ox, oy)) => {
                    let bend = rim * rim * 20.0 * s;
                    let seen = b.at(ox + fx + nx * bend, oy + fy + ny * bend);
                    // the bevel lets more through than the flat middle
                    let body = look.body * (1.0 - rim * rim * 0.35);
                    (std::array::from_fn(|k| seen[k] + (tint[k] - seen[k]) * body), 1.0)
                }
                None => (tint, 0.96),
            };
            // light on the bevel, strongest at the top left and bottom right
            let facing = (nx * -0.55 + ny * -0.83).abs();
            let edge = (1.0 - (depth - 0.8 * s).abs() / (1.1 * s)).clamp(0.0, 1.0);
            let light = (edge * (0.08 + 0.55 * facing * facing * facing) + rim * rim * rim * 0.09).min(1.0);
            for v in &mut c {
                *v += (255.0 - *v) * light;
            }
            over(&mut data[i..i + 4], c, cover * solid);
        }
    }
}

/// A Telegram icon mask, tinted, `size` wide and centred on (x, y).
pub fn stamp(pix: &mut Pixmap, png: &[u8], x: f32, y: f32, size: f32, c: Rgba) {
    let Ok(mut i) = Pixmap::decode_png(png) else { return };
    for p in i.pixels_mut() {
        let a = p.alpha();
        let m = |v: u8| (v as u16 * a as u16 / 255) as u8;
        if let Some(q) = tiny_skia::PremultipliedColorU8::from_rgba(m(c[0]), m(c[1]), m(c[2]), a) { *p = q; }
    }
    let k = size / i.width().max(i.height()) as f32;
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
    let at = tiny_skia::Transform::from_row(k, 0.0, 0.0, k, x - i.width() as f32 * k / 2.0, y - i.height() as f32 * k / 2.0);
    pix.draw_pixmap(0, 0, i.as_ref(), &paint, at, None);
}
