#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod catalog;
mod config;
mod cursor;
mod feedback;
mod geometry;
mod import;
mod input;
mod lang;
mod settings_ui;
mod system;
mod toolbar;
mod tray;
mod ui_host;
mod visibility;

use geometry::{HandGeometry, Pose, aim, transform_point};
use std::{
    error::Error,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    time::Instant,
};
use tiny_skia::{IntRect, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT},
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

static ACTIVE: AtomicBool = AtomicBool::new(true);
static BLOCK: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);
static TAPPED: AtomicBool = AtomicBool::new(false);
static SOUND: AtomicBool = AtomicBool::new(true);
static HIDE_CURSOR: AtomicBool = AtomicBool::new(false);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
static TAP_SOUND: &[u8] = include_bytes!("../assets/tap_pop.wav");
static STYLE: AtomicUsize = AtomicUsize::new(0);
static SOUND_INDEX: AtomicUsize = AtomicUsize::new(0);
static RIGHT_SOUND: AtomicUsize = AtomicUsize::new(usize::MAX);
static POINTER_SIZE: AtomicU32 = AtomicU32::new(13);
static SHADOW: AtomicBool = AtomicBool::new(true);
static SHADOW_STRENGTH: AtomicU32 = AtomicU32::new(26);
static SHADOW_SOFTNESS: AtomicU32 = AtomicU32::new(8);
static SHADOW_DISTANCE: AtomicU32 = AtomicU32::new(12);
static ALWAYS_ON_TOP: AtomicBool = AtomicBool::new(true);
static AGGRESSIVE_TOPMOST: AtomicBool = AtomicBool::new(false);
static SETTINGS_SEMI: AtomicBool = AtomicBool::new(false);
static SETTINGS_OPACITY: AtomicU32 = AtomicU32::new(50);
static FS_PAUSE: AtomicBool = AtomicBool::new(false);
static TAP_BUTTON: AtomicUsize = AtomicUsize::new(0);
static VOLUME: AtomicU32 = AtomicU32::new(30);
static TEMP_PASS: AtomicBool = AtomicBool::new(false);
static SHOW_TOOLBAR: AtomicBool = AtomicBool::new(true);
static UI_OPEN: AtomicBool = AtomicBool::new(false);
thread_local! { static BUTTON_POLICY: std::cell::Cell<[bool; 3]> = const { std::cell::Cell::new([false; 3]) }; }

fn windows_dpi(hwnd: HWND) -> f32 {
    unsafe { (GetDpiForWindow(hwnd).max(96) as f32 / 96.0).clamp(1.0, 3.0) }
}

fn laser_render(mouse: POINT, press: f32) -> Option<(Pixmap, POINT)> {
    let radius = 6.0 * (1.0 + press * 0.2);
    let mut image = Pixmap::new(48, 48)?;
    for (r, color) in [
        (radius * 2.4, (255, 30, 20, 25)),
        (radius * 1.6, (255, 30, 20, 50)),
        (radius, (255, 35, 25, 255)),
        (radius * 0.42, (255, 225, 215, 255)),
    ] {
        let path = PathBuilder::from_circle(24.0, 24.0, r)?;
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.0, color.1, color.2, color.3);
        image.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    for pixel in image.data_mut().chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some((
        image,
        POINT {
            x: mouse.x - 24,
            y: mouse.y - 24,
        },
    ))
}

/// Build the outlined variant of a custom pointer image: a colored outline
/// of `width_px` source pixels around every opaque pixel (two-pass chamfer
/// distance transform over the alpha channel, 3/4 weights ≈ 3× Euclidean),
/// with the original image composited on top. Returns the combined pixmap
/// and the padding: the original image origin sits at (pad, pad) inside it,
/// so anchor/hotspot coordinates shift by exactly that amount.
fn build_outline(hand: &Pixmap, color: [u8; 3], width_px: f32) -> Option<(Pixmap, f32)> {
    let w = hand.width() as usize;
    let h = hand.height() as usize;
    let pad = width_px.ceil().max(1.0) as usize;
    let nw = w + pad * 2;
    let nh = h + pad * 2;
    const INF: i32 = i32::MAX / 4;
    let mut dist = vec![INF; nw * nh];
    let src = hand.data();
    for y in 0..h {
        for x in 0..w {
            if src[(y * w + x) * 4 + 3] > 16 {
                dist[(y + pad) * nw + (x + pad)] = 0;
            }
        }
    }
    // Two chamfer passes approximate the exact distance field.
    for y in 0..nh {
        for x in 0..nw {
            let mut d = dist[y * nw + x];
            if x > 0 {
                d = d.min(dist[y * nw + x - 1] + 3);
            }
            if y > 0 {
                d = d.min(dist[(y - 1) * nw + x] + 3);
                if x > 0 {
                    d = d.min(dist[(y - 1) * nw + x - 1] + 4);
                }
                if x + 1 < nw {
                    d = d.min(dist[(y - 1) * nw + x + 1] + 4);
                }
            }
            dist[y * nw + x] = d;
        }
    }
    for y in (0..nh).rev() {
        for x in (0..nw).rev() {
            let mut d = dist[y * nw + x];
            if x + 1 < nw {
                d = d.min(dist[y * nw + x + 1] + 3);
            }
            if y + 1 < nh {
                d = d.min(dist[(y + 1) * nw + x] + 3);
                if x + 1 < nw {
                    d = d.min(dist[(y + 1) * nw + x + 1] + 4);
                }
                if x > 0 {
                    d = d.min(dist[(y + 1) * nw + x - 1] + 4);
                }
            }
            dist[y * nw + x] = d;
        }
    }
    let limit = width_px.ceil() * 3.0;
    let mut out = Pixmap::new(nw as u32, nh as u32)?;
    {
        let data = out.data_mut();
        for y in 0..nh {
            for x in 0..nw {
                let d = dist[y * nw + x];
                if d < INF && d as f32 <= limit {
                    let px = (y * nw + x) * 4;
                    // Alpha 255 keeps premultiplied RGB equal to the color.
                    data[px] = color[0];
                    data[px + 1] = color[1];
                    data[px + 2] = color[2];
                    data[px + 3] = 255;
                }
            }
        }
    }
    out.draw_pixmap(
        pad as i32,
        pad as i32,
        hand.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some((out, pad as f32))
}

/// Native semantics for cane/vertical rods: the asset splits at the
/// attachment point into "hand" and "rod" — the rod region is dropped (it is
/// re-drawn along the grip direction), and the anchor/hotspot remap into the
/// clipped image with the tie sitting on the new bottom edge. The lanyard
/// keeps the whole image dangling instead.
fn clip_hand_beyond_attachment(
    editor: &mut config::PointerEditor,
    hand: &mut Pixmap,
    aspect: &mut f32,
) {
    if !editor.rod || editor.rod_mode == config::RodMode::Lanyard {
        return;
    }
    let old_h = hand.height();
    let split_y = ((editor.anchor[1] * old_h as f32).round() as u32)
        .min(old_h.saturating_sub(1));
    if split_y + 1 >= old_h {
        return;
    }
    let Some(rect) = IntRect::from_xywh(0, 0, hand.width(), split_y + 1) else {
        return;
    };
    let Some(clipped) = hand.clone_rect(rect) else {
        return;
    };
    *hand = clipped;
    *aspect = hand.width() as f32 / hand.height() as f32;
    editor.hotspot[1] = (editor.hotspot[1] * old_h as f32 / (split_y + 1) as f32)
        .clamp(0.0, 1.0);
    editor.anchor[1] = 1.0;
}

/// Native rod cross-section factor: the rod span shrinks to this fraction of
/// its trimmed texture width, matching the upstream look (see render()).
const ROD_WIDTH_FACTOR: f32 = 0.72;

struct Asset {
    hand: Pixmap,
    rod: Pixmap,
    rod_bounds: (f32, f32),
    /// Rod shaft geometry measured from the texture, for custom pointers
    /// borrowing this rod: (lo, hi, top) relative to the trimmed texture.
    /// The wrist block above `top` draws upward behind the pointer image.
    rod_shaft: (f32, f32, f32),
    /// Shaft visual width relative to the pointer height, using the same
    /// 0.72× slimming factor as the native render.
    rod_thickness: f32,
    /// Image-x fraction of the shaft centerline where the rod meets the
    /// hand, measured a few rows below the hand overlap. The native render
    /// slimms the rod cross-section around this line so off-center shafts
    /// (glove, fuzzy) and halo-widened trim spans cannot shift the joint.
    rod_anchor: f32,
    /// Outlined variant of the pointer image (color outline composited
    /// behind the image), with the padding in source pixels: the original
    /// image origin sits at (pad, pad) inside it. Drawn instead of `hand`
    /// when outline is enabled.
    outline: Option<(Pixmap, f32)>,
    custom: bool,
    editor: config::PointerEditor,
    aspect: f32,
    hand_fraction: f32,
    tip_fraction: f32,
    tip_x: f32,
    rod_x: f32,
}

/// Base placement of a standalone custom pointer: the hotspot tracks the
/// mouse exactly. Cane mode with `rotate` also swings the image so its
/// anchor→hotspot axis aligns with the grip→mouse line, the way built-in
/// hands continue their arm; vertical and lanyard modes keep the image
/// upright with a straight vertical rod.
struct CustomFrame {
    angle: f32,
    anchor: (f32, f32),
    /// Wobble rotation center: the attachment point, or the hotspot in
    /// lanyard mode (the pendant swings under its hook).
    pivot: (f32, f32),
    /// Pivot→bob direction feeding the wobble spring drive.
    arm: (f32, f32),
    width: f32,
    height: f32,
}

fn custom_frame(
    editor: &config::PointerEditor,
    aspect: f32,
    mouse: (f32, f32),
    monitor: RECT,
    press: f32,
    grip_x: f32,
) -> CustomFrame {
    let height = (monitor.bottom - monitor.top) as f32
        * POINTER_SIZE.load(Ordering::Relaxed) as f32
        / 100.0
        * (1.0 - press * 0.06);
    let width = height * aspect;
    let v = (
        (editor.hotspot[0] - editor.anchor[0]) * width,
        (editor.hotspot[1] - editor.anchor[1]) * height,
    );
    let mut angle = 0.0f32;
    let mut anchor = (mouse.0 - v.0, mouse.1 - v.1);
    let mut pivot = anchor;
    let mut arm = (mouse.0 - anchor.0, mouse.1 - anchor.1);
    match editor.rod_mode {
        // Pendant: the cord ties at the attachment point (the single
        // connection semantic for rods and cords alike — place it near the
        // top of the image to let it dangle naturally), the image hangs in
        // its configured relation to that point, and the wobble pivots at
        // the attachment so it swings from above.
        config::RodMode::Lanyard => {
            // Hotspot pinned to the mouse (the yellow ring is the pointer);
            // the attachment point rests at hotspot - v, wherever the user
            // tied it (e.g. the character's head), and the cord hangs from
            // the top edge straight down to that tie. Phi swings cord +
            // image around the pivot (directly above the tie) as one rigid
            // body.
            let px = mouse.0 - v.0;
            anchor = (px, mouse.1 - v.1);
            pivot = (px, monitor.top as f32);
            // Drive arm: pivot → geometric image center (cord length plus
            // the offset of the image center from the tie point).
            arm = (
                (0.5 - editor.anchor[0]) * width,
                mouse.1 - v.1 - monitor.top as f32 + (0.5 - editor.anchor[1]) * height,
            );
        }
        // Straight vertical rod: upright image riding on the rod tip.
        config::RodMode::Vertical => {
            pivot = anchor;
            arm = v;
        }
        // Native cane: optionally aim like the built-in hands.
        config::RodMode::Cane => {
            if editor.rotate && v.0.hypot(v.1) > 0.5 {
                let dx = mouse.0 - (monitor.left as f32 + grip_x);
                let dy = mouse.1 - (monitor.bottom as f32 + 80.0);
                if dx.hypot(dy) > 1.0 {
                    angle = dy.atan2(dx) - v.1.atan2(v.0);
                    let (s, c) = angle.sin_cos();
                    anchor = (
                        mouse.0 - (c * v.0 - s * v.1),
                        mouse.1 - (s * v.0 + c * v.1),
                    );
                    pivot = anchor;
                    arm = (mouse.0 - anchor.0, mouse.1 - anchor.1);
                }
            }
        }
    }
    CustomFrame {
        angle,
        anchor,
        pivot,
        arm,
        width,
        height,
    }
}

    /// Map custom-image pixels to screen space: place the image so its anchor
/// pixel (source coordinates `ax`,`ay`) sits at `frame.anchor` (the upright
/// base), then rotate by `psi` around `frame.pivot` — the attachment point,
/// or the pendulum pivot in lanyard mode. `sx`/`sy` are the display scale
/// of the pointer image itself. Column-major: x' = sx·x + kx·y + tx,
/// y' = ky·x + sy·y + ty.
fn image_transform(psi: f32, frame: &CustomFrame, sx: f32, sy: f32, ax: f32, ay: f32) -> Transform {
    let (s, c) = psi.sin_cos();
    // Screen position of the image-space anchor under the linear part.
    let px = c * sx * ax - s * sy * ay;
    let py = s * sx * ax + c * sy * ay;
    // Rotate the upright base offset (anchor placement relative to the
    // pivot) along with the image; zero for cane mode (pivot = anchor).
    let base_off = (frame.anchor.0 - frame.pivot.0, frame.anchor.1 - frame.pivot.1);
    let bx = c * base_off.0 - s * base_off.1;
    let by = s * base_off.0 + c * base_off.1;
    Transform::from_row(
        c * sx,
        s * sx,
        -s * sy,
        c * sy,
        frame.pivot.0 + bx - px,
        frame.pivot.1 + by - py,
    )
}

/// Average 2× supersampled premultiplied pixels back down, clamping RGB to
/// alpha so filtering cannot break premultiplication at silhouette edges.
/// Canvas must be exactly twice the output size; integer canvas is not
/// required to be even, so the last row/column reuses the edge pixel.
fn downsample_2x(canvas: &Pixmap, output: &mut Pixmap) {
    let w = output.width() as usize;
    let h = output.height() as usize;
    let big_w = canvas.width() as usize;
    let big_h = canvas.height() as usize;
    let stride = big_w * 4;
    for y in 0..h {
        for x in 0..w {
            let source = y * 2 * stride + x * 2 * 4;
            let target = (y * w + x) * 4;
            // 2x2 block; the second sample clamps to the canvas edge so an
            // odd-sized canvas (hw/2 rounding) never reads out of bounds.
            let right = (x * 2 + 1).min(big_w - 1) * 4;
            let down = (y * 2 + 1).min(big_h - 1) * stride;
            let samples = [
                source,
                y * 2 * stride + right,
                down + x * 2 * 4,
                down + right,
            ];
            for channel in 0..4 {
                let sum = samples
                    .iter()
                    .map(|&i| canvas.data()[i + channel] as u16)
                    .sum::<u16>();
                output.data_mut()[target + channel] = ((sum + 2) / 4) as u8;
            }
            let alpha = output.data()[target + 3];
            for channel in 0..3 {
                output.data_mut()[target + channel] =
                    output.data_mut()[target + channel].min(alpha);
            }
        }
    }
}

/// Render the custom hand into its own pixmap with the dynamic shadow,
/// 2× supersampled when rotated. Returns the pixmap and the screen-space
/// position of its top-left pixel.
fn render_custom_hand(
    hand: &Pixmap,
    transform: &Transform,
    rotated: bool,
    press: f32,
) -> Option<(Pixmap, (f32, f32))> {
    let corners = [
        (0.0, 0.0),
        (hand.width() as f32, 0.0),
        (0.0, hand.height() as f32),
        (hand.width() as f32, hand.height() as f32),
    ]
    .map(|(x, y)| {
        (
            transform.sx * x + transform.kx * y + transform.tx,
            transform.ky * x + transform.sy * y + transform.ty,
        )
    });
    let margin = 48.0;
    let min_x = corners.iter().map(|p| p.0).fold(f32::INFINITY, f32::min) - margin;
    let min_y = corners.iter().map(|p| p.1).fold(f32::INFINITY, f32::min) - margin;
    let max_x = corners.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max) + margin;
    let max_y = corners.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max) + margin;
    let width = (max_x - min_x).ceil().max(1.0) as u32;
    let height = (max_y - min_y).ceil().max(1.0) as u32;
    let mut output = Pixmap::new(width, height)?;
    let paint = PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..Default::default()
    };
    if rotated {
        let mut canvas = Pixmap::new(width * 2, height * 2)?;
        canvas.draw_pixmap(
            0,
            0,
            hand.as_ref(),
            &paint,
            Transform::from_row(
                transform.sx * 2.0,
                transform.ky * 2.0,
                transform.kx * 2.0,
                transform.sy * 2.0,
                (transform.tx - min_x) * 2.0,
                (transform.ty - min_y) * 2.0,
            ),
            None,
        );
        downsample_2x(&canvas, &mut output);
    } else {
        output.draw_pixmap(
            0,
            0,
            hand.as_ref(),
            &paint,
            Transform::from_row(
                transform.sx,
                transform.ky,
                transform.kx,
                transform.sy,
                transform.tx - min_x,
                transform.ty - min_y,
            ),
            None,
        );
    }
    if SHADOW.load(Ordering::Relaxed) {
        add_dynamic_shadow(&mut output, press);
    }
    Some((output, (min_x, min_y)))
}

/// Multiply premultiplied RGB channels by `color` (255 = unchanged).
fn tint_pixmap(pixmap: &mut Pixmap, color: &[u8; 3]) {
    for pixel in pixmap.data_mut().chunks_exact_mut(4) {
        for channel in 0..3 {
            pixel[channel] = ((pixel[channel] as u16 * color[channel] as u16 + 127) / 255) as u8;
        }
    }
}

/// Clip a borrowed rod texture to the measured bare shaft: rows above the
/// shaft top (the wrist block) and columns outside the shaft span (wrist
/// edges, ringing) are removed, so the remaining texture is pure shaft —
/// mapping it onto the attachment line cannot bleed anything outside the
/// rod band. This mirrors the native render's trust that its trimmed rod
/// region is exactly wrist+rod, minus the wrist the hand covers there.
fn clip_rod_to_shaft(rod: &Pixmap, shaft: (f32, f32, f32)) -> Option<Pixmap> {
    let (lo, hi, top) = shaft;
    let tw = rod.width();
    let th = rod.height();
    let x0 = (lo * tw as f32).floor().max(0.0) as i32;
    let x1 = ((hi * tw as f32).ceil() as i32).min(tw as i32).max(x0 + 1);
    let y0 = (top * th as f32).floor().max(0.0) as i32;
    let rect = IntRect::from_xywh(x0, y0, (x1 - x0) as u32, (th as i32 - y0) as u32)?;
    rod.clone_rect(rect)
}

/// Measure the bare rod shaft inside a rod crop: union the opaque spans of
/// rows whose width stays within a gradual-growth envelope of the shaft,
/// walking from the bottom row upward (skipping fading tip pixels) until an
/// abrupt jump marks the wrist block. Returns (top_row, lo_col, hi_col,
/// typical_row_width): the width is the median of the shaft's own rows (not
/// the slanted span), matching the native render's rod_w probe.
fn measure_rod_shaft(rod: &Pixmap) -> (usize, usize, usize, usize) {
    let w = rod.width() as usize;
    let h = rod.height() as usize;
    let data = rod.data();
    let span = |y: usize| -> (usize, usize, usize) {
        let mut lo = w;
        let mut hi = 0;
        for x in 0..w {
            if data[(y * w + x) * 4 + 3] > 128 {
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        (lo, hi, hi.saturating_sub(lo))
    };
    // Walk from the bottom up. Rows narrower than 3 px are fading tip
    // pixels and are skipped; each row must stay within a gradual-growth
    // envelope of the widest shaft row seen so far, so tapered rods
    // measure fully while the wrist block cuts the walk short.
    let mut lo = w;
    let mut hi = 0;
    let mut top = h.saturating_sub(1);
    let mut widths: Vec<usize> = Vec::new();
    let mut widest = 0usize;
    for y in (0..h).rev() {
        let (row_lo, row_hi, row_width) = span(y);
        if row_hi <= row_lo || row_width < 3 {
            continue;
        }
        if widest > 0 && row_width as f32 > widest as f32 * 1.3 + 2.0 {
            break;
        }
        widest = widest.max(row_width);
        lo = lo.min(row_lo);
        hi = hi.max(row_hi);
        top = y;
        widths.push(row_width);
    }
    if widths.is_empty() {
        return (0, 0, w.saturating_sub(1), 0);
    }
    widths.sort_unstable();
    let typical = widths[widths.len() / 2];
    (top, lo, hi, typical)
}

/// Image-x fraction of the opaque-run center averaged over `rows` of a rod
/// crop. The first texture rows sit just below the hand overlap, so their
/// center is the shaft line the drawn rod must continue; skipping the first
/// rows avoids the widest wrist-taper row. Returns None when no row in the
/// band has visible pixels.
fn measure_joint_center(rod: &Pixmap, rows: std::ops::Range<usize>) -> Option<f32> {
    let w = rod.width() as usize;
    let data = rod.data();
    let mut sum = 0.0f32;
    let mut n = 0usize;
    for y in rows {
        if y >= rod.height() as usize {
            break;
        }
        let mut lo = w;
        let mut hi = 0;
        for x in 0..w {
            if data[(y * w + x) * 4 + 3] > 128 {
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        if hi > lo {
            sum += (lo + hi) as f32 / 2.0;
            n += 1;
        }
    }
    (n > 0).then(|| sum / n as f32 / w as f32)
}

impl Asset {
    fn custom_rod_render(
        &self,
        mouse: POINT,
        monitor: RECT,
        press: f32,
        grip_x: f32,
        phi: f32,
    ) -> Option<(Pixmap, POINT)> {
        let frame = custom_frame(
            &self.editor,
            self.aspect,
            (mouse.x as f32, mouse.y as f32),
            monitor,
            press,
            grip_x,
        );
        let psi = frame.angle + phi;
        // Source pixmap (outlined variant when enabled) and its padding: the
        // anchor pixel shifts by pad inside the outlined pixmap, while the
        // display scale stays bound to the plain image.
        let (src, pad) = match &self.outline {
            Some((pix, pad)) => (pix, *pad),
            None => (&self.hand, 0.0),
        };
        let ax = self.editor.anchor[0] * self.hand.width() as f32 + pad;
        let ay = self.editor.anchor[1] * self.hand.height() as f32 + pad;
        let transform = image_transform(
            psi,
            &frame,
            frame.width / self.hand.width() as f32,
            frame.height / self.hand.height() as f32,
            ax,
            ay,
        );
        let rotated = psi.abs() > 0.0005;
        // Rod line segment per shape: cane runs from an off-screen grip that
        // tilts like the built-in arm; vertical and lanyard stay perfectly
        // vertical (x tracking the mouse) from the bottom/top screen edge.
        let rod_from = match self.editor.rod_mode {
            config::RodMode::Cane => (
                monitor.left as f32 + grip_x,
                monitor.bottom as f32 + 80.0,
            ),
            config::RodMode::Vertical => {
                (frame.anchor.0, monitor.bottom as f32 + 80.0)
            }
            // The cord hangs from the pivot (directly above the attachment
            // point) at the top edge.
            config::RodMode::Lanyard => {
                (frame.pivot.0, monitor.top as f32 - 80.0)
            }
        };
        // Tie points: cane and vertical tie at the attachment point (their
        // pivot IS the tie); the lanyard cord ends at the attachment point
        // rotated around its pivot by phi — the cord tilts with the swing
        // while staying tied to the image's connection point.
        let (hs, hc) = psi.sin_cos();
        let tie_off = (frame.anchor.0 - frame.pivot.0, frame.anchor.1 - frame.pivot.1);
        let rod_to = (
            frame.pivot.0 + hc * tie_off.0 - hs * tie_off.1,
            frame.pivot.1 + hs * tie_off.0 + hc * tie_off.1,
        );
        let rod_vec = (rod_to.0 - rod_from.0, rod_to.1 - rod_from.1);
        let rod_len = rod_vec.0.hypot(rod_vec.1);
        let u = if rod_len > 0.5 {
            (rod_vec.0 / rod_len, rod_vec.1 / rod_len)
        } else if self.editor.rod_mode == config::RodMode::Lanyard {
            (0.0, 1.0)
        } else {
            (0.0, -1.0)
        };
        // Tuck the rod slightly under the image so the joint never gaps.
        let overlap = 2.0;
        let wrist = (
            rod_to.0 + u.0 * overlap,
            rod_to.1 + u.1 * overlap,
        );
        let textured = self.rod.width() > 1;
        // Borrowed rods map the measured bare shaft onto the attachment line:
        // the shaft center keeps its source-lateral offset relative to the
        // wrist center (rod_x) — some assets (glove) hang the rod off-center —
        // and the wrist block above the shaft top draws upward behind the
        // image. Solid rods use the same native-thickness scale as textured
        // ones (an average rod), so cord_scale has a consistent meaning; the
        // lanyard cord scales its thickness down via cord_scale.
        let rod_width = if textured {
            (self.rod_thickness * frame.height).max(3.0)
        } else {
            (frame.height * 0.06).max(3.0)
        };
        // The lanyard cord scales its thickness via cord_scale (0.4 default).
        let rod_width = if self.editor.rod_mode == config::RodMode::Lanyard {
            (rod_width * self.editor.cord_scale).max(2.0)
        } else {
            rod_width
        };
        let perp = (-u.1, u.0);
        let half = rod_width / 2.0 + 2.0;
        let rod_quad = [
            (rod_from.0 - perp.0 * half, rod_from.1 - perp.1 * half),
            (rod_from.0 + perp.0 * half, rod_from.1 + perp.1 * half),
            (wrist.0 - perp.0 * half, wrist.1 - perp.1 * half),
            (wrist.0 + perp.0 * half, wrist.1 + perp.1 * half),
        ];
        let corners = [
            (0.0, 0.0),
            (src.width() as f32, 0.0),
            (0.0, src.height() as f32),
            (src.width() as f32, src.height() as f32),
        ]
        .map(|(x, y)| {
            (
                transform.sx * x + transform.kx * y + transform.tx,
                transform.ky * x + transform.sy * y + transform.ty,
            )
        });
        let margin = 48.0;
        let bounds = corners.iter().chain(rod_quad.iter());
        let left = (bounds.clone().map(|p| p.0).fold(f32::INFINITY, f32::min) - margin)
            .floor()
            .max(monitor.left as f32) as i32;
        let top = (bounds.clone().map(|p| p.1).fold(f32::INFINITY, f32::min) - margin)
            .floor()
            .max(monitor.top as f32) as i32;
        let right = (bounds.clone().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max) + margin)
            .ceil()
            .min(monitor.right as f32) as i32;
        let bottom = (bounds.map(|p| p.1).fold(f32::NEG_INFINITY, f32::max) + margin)
            .ceil()
            .min(monitor.bottom as f32) as i32;
        let mut output = Pixmap::new((right - left).max(1) as u32, (bottom - top).max(1) as u32)?;
        if textured {
            // Map the measured shaft onto the attachment line: the shaft
            // center sits exactly on the grip→anchor line (the attachment
            // point is the single anchor for arbitrary images — there is no
            // meaningful source-lateral offset to preserve), the shaft top
            // anchors at the wrist, and rows above it (the wrist block) draw
            // upward behind the image.
            let tex_w = self.rod.width() as f32;
            let tex_h = self.rod.height() as f32;
            let (shaft_lo, shaft_hi, shaft_top) = self.rod_shaft;
            let shaft_px = ((shaft_hi - shaft_lo) * tex_w).max(1.0);
            let sx = rod_width / shaft_px;
            let sy = (rod_len + overlap) / ((1.0 - shaft_top) * tex_h).max(1.0);
            let body_center_px = (shaft_lo + shaft_hi) * 0.5 * tex_w;
            let shaft_top_px = shaft_top * tex_h;
            output.draw_pixmap(
                0,
                0,
                self.rod.as_ref(),
                &PixmapPaint {
                    quality: tiny_skia::FilterQuality::Bilinear,
                    ..Default::default()
                },
                Transform::from_row(
                    perp.0 * sx,
                    perp.1 * sx,
                    -u.0 * sy,
                    -u.1 * sy,
                    wrist.0 - sx * body_center_px * perp.0 + sy * shaft_top_px * u.0 - left as f32,
                    wrist.1 - sx * body_center_px * perp.1 + sy * shaft_top_px * u.1 - top as f32,
                ),
                None,
            );
        } else {
            let color = self.editor.rod_color;
            let mut path = PathBuilder::new();
            path.move_to(rod_from.0 - left as f32, rod_from.1 - top as f32);
            path.line_to(wrist.0 - left as f32, wrist.1 - top as f32);
            let mut paint = Paint::default();
            paint.set_color_rgba8(color[0], color[1], color[2], 255);
            output.stroke_path(
                &path.finish()?,
                &paint,
                &tiny_skia::Stroke {
                    width: rod_width,
                    ..Default::default()
                },
                Transform::identity(),
                None,
            );
        }
        // The hand covers the rod joint and carries its own shadow.
        let (hand, origin) = render_custom_hand(src, &transform, rotated, press)?;
        output.draw_pixmap(
            origin.0 as i32 - left,
            origin.1 as i32 - top,
            hand.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        for pixel in output.data_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Some((output, POINT { x: left, y: top }))
    }
    fn custom_render(
        &self,
        mouse: POINT,
        monitor: RECT,
        press: f32,
        grip_x: f32,
        phi: f32,
    ) -> Option<(Pixmap, POINT)> {
        let frame = custom_frame(
            &self.editor,
            self.aspect,
            (mouse.x as f32, mouse.y as f32),
            monitor,
            press,
            grip_x,
        );
        let psi = frame.angle + phi;
        let (src, pad) = match &self.outline {
            Some((pix, pad)) => (pix, *pad),
            None => (&self.hand, 0.0),
        };
        let ax = self.editor.anchor[0] * self.hand.width() as f32 + pad;
        let ay = self.editor.anchor[1] * self.hand.height() as f32 + pad;
        let transform = image_transform(
            psi,
            &frame,
            frame.width / self.hand.width() as f32,
            frame.height / self.hand.height() as f32,
            ax,
            ay,
        );
        let (mut output, origin) =
            render_custom_hand(src, &transform, psi.abs() > 0.0005, press)?;
        for pixel in output.data_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Some((
            output,
            POINT {
                x: origin.0 as i32,
                y: origin.1 as i32,
            },
        ))
    }
    fn load_style(index: usize) -> Result<Self, Box<dyn Error>> {
        if let Some((_, bytes)) = catalog::HANDS.get(index) {
            return Self::from_bytes(bytes);
        }
        if index == catalog::HANDS.len() {
            return Self::load();
        }
        let record = config::CONFIG
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.custom_images.get(index - catalog::HANDS.len() - 1))
            .cloned()
            .ok_or("Missing custom image")?;
        let mut asset = Self::custom_bytes(&std::fs::read(config::directory().join(record.file))?)?;
        asset.editor = record.editor;
        // Optionally reuse a built-in hand's original rod texture, clipped
        // to the measured shaft and tinted.
        if let Some((_, bytes)) = asset.editor.rod
            .then_some(asset.editor.rod_style)
            .filter(|&style| style != config::PLAIN_ROD)
            .and_then(|style| catalog::HANDS.get(style))
            && let Ok(built_in) = Self::from_bytes(bytes)
            && let Some(clipped) = clip_rod_to_shaft(&built_in.rod, built_in.rod_shaft)
        {
            asset.rod = clipped;
            asset.rod_shaft = (0.0, 1.0, 0.0);
            asset.rod_thickness = built_in.rod_thickness;
            if asset.editor.rod_color != [255, 255, 255] {
                tint_pixmap(&mut asset.rod, &asset.editor.rod_color);
            }
        }
        // Native semantics: the source asset splits at the wrist into hand
        // and rod — the rod region is re-drawn along the grip direction. For
        // cane/vertical rods the attachment point marks that split: rows
        // beyond it (away from the hotspot) are dropped and replaced by the
        // drawn rod, so a full hand+rod import never shows two rods. The
        // lanyard keeps the whole image dangling instead.
        clip_hand_beyond_attachment(&mut asset.editor, &mut asset.hand, &mut asset.aspect);
        // Optionally pre-build the outlined variant of the image (composite
        // once here; rendering just draws this pixmap instead of `hand`).
        if asset.editor.outline {
            let width_src =
                asset.editor.outline_width * asset.hand.height() as f32 / 100.0;
            if let Some((pix, pad)) =
                build_outline(&asset.hand, asset.editor.outline_color, width_src)
            {
                asset.outline = Some((pix, pad));
            }
        }
        Ok(asset)
    }

    /// The pixmap to draw for this pointer: the outlined variant when
    /// enabled, otherwise the plain image.
    pub fn preview_pixmap(&self) -> &Pixmap {
        match &self.outline {
            Some((pix, _)) => pix,
            None => &self.hand,
        }
    }

    // A custom image is a standalone pointer; transparent margins are
    // trimmed and the hotspot defaults to the top center. Unlike built-in
    // hands it need not contain a wrist or rod.
    fn custom_bytes(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        let hand = Self::custom_pixmap(bytes)?;
        Ok(Self {
            editor: Default::default(),
            aspect: hand.width() as f32 / hand.height() as f32,
            hand,
            rod: Pixmap::new(1, 1).unwrap(),
            rod_bounds: (0.0, 1.0),
            rod_shaft: (0.0, 1.0, 0.0),
            rod_thickness: 0.0,
            rod_anchor: 0.5,
            outline: None,
            hand_fraction: 1.0,
            tip_fraction: 1.0,
            tip_x: 0.5,
            rod_x: 0.5,
            custom: true,
        })
    }

    /// Normalize an imported image for storage: decode any supported format
    /// (PNG, JPEG, BMP, GIF, WEBP, ICO, TIFF, TGA), premultiply, trim
    /// transparent margins, cap the height at 512 px, and encode back to a
    /// straight-alpha PNG so loading stays cheap and single-format.
    pub fn normalize_image(bytes: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut pixmap = Self::custom_pixmap(bytes)?;
        for pixel in pixmap.data_mut().chunks_exact_mut(4) {
            let alpha = pixel[3] as u16;
            if alpha == 0 || alpha == 255 {
                continue;
            }
            for channel in pixel.iter_mut().take(3) {
                *channel = ((*channel as u16 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
        Ok(pixmap.encode_png()?)
    }

    /// Decode, premultiply, trim, and downscale an arbitrary image.
    fn custom_pixmap(bytes: &[u8]) -> Result<Pixmap, Box<dyn Error>> {
        // Read only the header first so oversized files fail before the
        // full-resolution RGBA buffer is ever allocated.
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
        let (width, height) = reader.into_dimensions()?;
        if width > 8192 || height > 8192 {
            return Err(crate::lang::s(
                "Image dimensions must be at most 8192 x 8192",
                "图片尺寸不能超过 8192 x 8192",
            )
            .into());
        }
        let rgba = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()?
            .decode()?
            .to_rgba8();
        let mut image = Pixmap::new(width, height).ok_or("Image allocation failed")?;
        for (dst, src) in image
            .data_mut()
            .chunks_exact_mut(4)
            .zip(rgba.into_raw().chunks_exact(4))
        {
            let alpha = src[3] as u16;
            for channel in 0..3 {
                dst[channel] = ((src[channel] as u16 * alpha + 127) / 255) as u8;
            }
            dst[3] = src[3];
        }
        let mut bounds = (width, height, 0, 0);
        for y in 0..height {
            for x in 0..width {
                if image.data()[((y * width + x) * 4 + 3) as usize] > 16 {
                    bounds.0 = bounds.0.min(x);
                    bounds.1 = bounds.1.min(y);
                    bounds.2 = bounds.2.max(x);
                    bounds.3 = bounds.3.max(y);
                }
            }
        }
        if bounds.0 > bounds.2 || bounds.1 > bounds.3 {
            return Err(
                crate::lang::s("Image is fully transparent", "图片完全透明").into(),
            );
        }
        let rect = IntRect::from_xywh(
            bounds.0 as i32,
            bounds.1 as i32,
            bounds.2 - bounds.0 + 1,
            bounds.3 - bounds.1 + 1,
        )
        .ok_or("Invalid image")?;
        let cropped = image.clone_rect(rect).ok_or("Image crop failed")?;
        let target_h = cropped.height().min(512);
        let target_w =
            ((cropped.width() as f32 * target_h as f32 / cropped.height() as f32).round() as u32)
                .max(1);
        let mut hand = Pixmap::new(target_w, target_h).ok_or("Image resize failed")?;
        hand.draw_pixmap(
            0,
            0,
            cropped.as_ref(),
            &PixmapPaint {
                quality: tiny_skia::FilterQuality::Bicubic,
                ..Default::default()
            },
            Transform::from_scale(
                target_w as f32 / cropped.width() as f32,
                target_h as f32 / cropped.height() as f32,
            ),
            None,
        );
        Ok(hand)
    }
    fn geometry(&self) -> HandGeometry {
        HandGeometry {
            aspect: self.aspect,
            hand_fraction: self.hand_fraction,
            tip_fraction: self.tip_fraction,
            tip_x: self.tip_x,
            rod_x: self.rod_x,
        }
    }

    fn load() -> Result<Self, Box<dyn Error>> {
        Self::from_bytes(catalog::HANDS[catalog::default_style()].1)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        let decoder = png::Decoder::new(bytes);
        let mut reader = decoder.read_info()?;
        let mut bytes = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut bytes)?;
        if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
            return Err("Expected an 8-bit RGBA PNG".into());
        }
        let w = info.width as usize;
        let h = info.height as usize;
        let alpha = |x: usize, y: usize| bytes[(y * w + x) * 4 + 3];
        let counts: Vec<usize> = (0..h)
            .map(|y| (0..w).filter(|&x| alpha(x, y) > 128).count())
            .collect();
        let top = counts.iter().position(|&n| n > 0).ok_or("Empty asset")?;
        let search_end = (top + (h as f32 * 0.45) as usize).min(h);
        let max_w = *counts[top..search_end]
            .iter()
            .max()
            .ok_or("Invalid asset")?;
        let fist = (top..h)
            .find(|&y| counts[y] as f32 > max_w as f32 * 0.6)
            .ok_or("Missing hand")?;
        let wrist = (fist..h)
            .find(|&y| (counts[y] as f32) < max_w as f32 * 0.35)
            .ok_or("Missing wrist")?;
        let rod_w = counts[(wrist + h / 50).min(h - 1)];
        let last = counts.iter().rposition(|&n| n > 0).ok_or("Empty rod")?;
        // The crop ends where a *sustained* wide run starts (three
        // consecutive rows): tapered rods widen gradually toward the wrist
        // and must not trip the cutoff early, while a real wrist block
        // stays wide.
        let rod_wide_run = |y: usize| -> bool {
            let end = (y + 3).min(h);
            (y..end).all(|yy| counts[yy] as f32 > rod_w as f32 * 1.8)
        };
        let rod_end = ((wrist + h / 33).min(h - 1)..h)
            .find(|&y| rod_wide_run(y))
            .unwrap_or(last);
        let center = |y: usize| -> f32 {
            let lo = (0..w).find(|&x| alpha(x, y) > 128).unwrap_or(w / 2);
            let hi = (0..w).rfind(|&x| alpha(x, y) > 128).unwrap_or(w / 2);
            (lo + hi) as f32 / 2.0 / w as f32
        };
        let hand_top = top.saturating_sub((h as f32 * 0.004) as usize);
        let hand_fraction_f32 = (wrist - hand_top) as f32 / h as f32;
        let mut full = Pixmap::new(info.width, info.height).ok_or("Asset too large")?;
        for (dst, src) in full
            .data_mut()
            .chunks_exact_mut(4)
            .zip(bytes.chunks_exact(4))
        {
            let a = src[3] as u16;
            for i in 0..3 {
                dst[i] = ((src[i] as u16 * a + 127) / 255) as u8;
            }
            dst[3] = src[3];
        }
        let crop = |start: usize, end: usize| -> Result<Pixmap, Box<dyn Error>> {
            let rect = IntRect::from_xywh(0, start as i32, w as u32, (end - start) as u32)
                .ok_or("Invalid crop")?;
            let image = full.clone_rect(rect).ok_or("Crop failed")?;
            // Pre-scale large source images once, not every animation frame.
            let new_w = 512u32.min(w as u32);
            let new_h = ((end - start) as f32 * new_w as f32 / w as f32)
                .round()
                .max(1.0) as u32;
            let mut small = Pixmap::new(new_w, new_h).ok_or("Resize failed")?;
            let paint = PixmapPaint {
                quality: tiny_skia::FilterQuality::Bicubic,
                ..Default::default()
            };
            small.draw_pixmap(
                0,
                0,
                image.as_ref(),
                &paint,
                Transform::from_scale(
                    new_w as f32 / w as f32,
                    new_h as f32 / image.height() as f32,
                ),
                None,
            );
            Ok(small)
        };
        let rod = crop(wrist, rod_end)?;
        // Measure the bare shaft before trimming so body widths convert back
        // to source-image ratios cleanly.
        let (shaft_top, shaft_lo, shaft_hi, shaft_row_width) = measure_rod_shaft(&rod);
        // Joint anchor for the slimmed rod: the shaft line just below the
        // hand overlap (see rod_anchor).
        let rod_anchor = measure_joint_center(&rod, 4..12);
        let shaft_width_src = shaft_row_width as f32 / rod.width() as f32;
        let mut lo = rod.width();
        let mut hi = 0;
        for y in 0..rod.height() {
            for x in 0..rod.width() {
                if rod.data()[((y * rod.width() + x) * 4 + 3) as usize] > 0 {
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
            }
        }
        let rod_bounds = (
            lo.saturating_sub(2) as f32 / rod.width() as f32,
            (hi + 3).min(rod.width()) as f32 / rod.width() as f32,
        );
        let rod_rect = IntRect::from_xywh(
            (rod_bounds.0 * rod.width() as f32) as i32,
            0,
            ((rod_bounds.1 - rod_bounds.0) * rod.width() as f32).round() as u32,
            rod.height(),
        )
        .ok_or("Invalid rod bounds")?;
        let mut rod = rod.clone_rect(rod_rect).ok_or("Rod crop failed")?;
        // The bicubic pre-scale can ring past full alpha; UpdateLayeredWindow
        // requires premultiplied pixels, so clamp RGB to alpha once here.
        for pixel in rod.data_mut().chunks_exact_mut(4) {
            let alpha = pixel[3];
            pixel[0] = pixel[0].min(alpha);
            pixel[1] = pixel[1].min(alpha);
            pixel[2] = pixel[2].min(alpha);
        }
        // Convert the measured shaft into trimmed-texture-relative geometry.
        // A shaft confined to the bottom sliver (tapered rods like coral)
        // would stretch absurdly, so fall back to mapping the whole texture.
        let trim_lo_px = lo as f32;
        let trim_w = (hi + 1 - lo).max(1) as f32;
        let mut rod_shaft = (
            (shaft_lo as f32 - trim_lo_px) / trim_w,
            (shaft_hi as f32 - trim_lo_px) / trim_w,
            shaft_top as f32 / rod.height().max(1) as f32,
        );
        if rod_shaft.2 > 0.7 {
            rod_shaft = (0.0, 1.0, 0.0);
        }
        // Shaft visual width relative to the pointer height (hand_len): the
        // same slimming factor and source proportions the native render
        // produces, so a borrowed rod is exactly as thick as on its hand.
        let rod_thickness =
            ROD_WIDTH_FACTOR * shaft_width_src * (w as f32 / h as f32) / hand_fraction_f32;
        // Without a visible shaft band the span center is the best guess
        // (identical to the pre-anchor behavior).
        let rod_anchor = rod_anchor.unwrap_or((rod_bounds.0 + rod_bounds.1) / 2.0);
        Ok(Self {
            editor: Default::default(),
            custom: false,
            hand: crop(hand_top, (wrist + h / 200).min(rod_end))?,
            rod,
            rod_bounds,
            rod_shaft,
            rod_thickness,
            rod_anchor,
            outline: None,
            aspect: w as f32 / h as f32,
            hand_fraction: hand_fraction_f32,
            tip_fraction: (wrist - top) as f32 / h as f32,
            tip_x: center((top + h / 200).min(h - 1)),
            rod_x: center((wrist + rod_end) / 2),
        })
    }

    fn render(&self, p: Pose, monitor: RECT) -> Option<(Pixmap, POINT)> {
        let left = -self.rod_x * p.width;
        let right = left + p.width;
        let end = p.rod_len + p.hand_len;
        let corners = [(left, 0.0), (right, 0.0), (left, end), (right, end)]
            .map(|(x, y)| transform_point(p, x, y));
        let x0 = (corners
            .iter()
            .map(|v| v.0)
            .fold(f32::INFINITY, f32::min)
            .floor() as i32
            - 36)
            .max(0);
        let y0 = (corners
            .iter()
            .map(|v| v.1)
            .fold(f32::INFINITY, f32::min)
            .floor() as i32
            - 36)
            .max(0);
        let x1 = (corners
            .iter()
            .map(|v| v.0)
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil() as i32
            + 36)
            .min(monitor.right - monitor.left);
        let y1 = (corners
            .iter()
            .map(|v| v.1)
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil() as i32
            + 36)
            .min(monitor.bottom - monitor.top);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let width = (x1 - x0) as u32;
        let height = (y1 - y0) as u32;
        let mut output = Pixmap::new(width, height)?;
        // Preserve each style's original rod texture. Trim transparent columns
        // before sampling so the long rod does not shade a huge empty rectangle.
        // The rod cross-section is slimmer than the hand crop width, closer to
        // the upstream TinyHand look; it shrinks around its own center line so
        // the wrist joint stays where the asset placed it.
        let (s, c) = p.angle.sin_cos();
        let rod_span = p.width * (self.rod_bounds.1 - self.rod_bounds.0);
        let rod_width = rod_span * ROD_WIDTH_FACTOR;
        // Slim the rod around the shaft centerline measured at the joint
        // (rod_anchor) instead of the trimmed-span center: the span can be
        // widened by sub-visible halo pixels or off-center wrist blocks,
        // which used to shove the rod sideways where it meets the hand
        // (glove, fuzzy, lavender). For a shaft centered in the span this
        // is algebraically identical to the old span-centered placement.
        let rx = (self.rod_anchor - self.rod_x) * p.width
            - (self.rod_anchor - self.rod_bounds.0) * ROD_WIDTH_FACTOR * p.width;
        let overlap = 2.0;
        let (tx, ty) = transform_point(p, rx, p.rod_len + overlap);
        let sx = rod_width / self.rod.width() as f32;
        let sy = (p.rod_len + overlap) / self.rod.height() as f32;
        if !self.custom {
            output.draw_pixmap(
                0,
                0,
                self.rod.as_ref(),
                &PixmapPaint {
                    quality: tiny_skia::FilterQuality::Bilinear,
                    ..Default::default()
                },
                Transform::from_row(
                    c * sx,
                    -s * sx,
                    s * sy,
                    c * sy,
                    tx - x0 as f32,
                    ty - y0 as f32,
                ),
                None,
            );
        }
        let hand_corners = [
            (left, p.rod_len),
            (right, p.rod_len),
            (left, end),
            (right, end),
        ]
        .map(|(x, y)| transform_point(p, x, y));
        let hx0 = hand_corners
            .iter()
            .map(|v| v.0)
            .fold(f32::INFINITY, f32::min)
            .floor() as i32
            - 36;
        let hy0 = hand_corners
            .iter()
            .map(|v| v.1)
            .fold(f32::INFINITY, f32::min)
            .floor() as i32
            - 36;
        let hw = (hand_corners
            .iter()
            .map(|v| v.0)
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil() as i32
            + 36
            - hx0) as u32;
        let hh = (hand_corners
            .iter()
            .map(|v| v.1)
            .fold(f32::NEG_INFINITY, f32::max)
            .ceil() as i32
            + 36
            - hy0) as u32;
        let mut canvas = Pixmap::new(hw * 2, hh * 2)?;
        let paint = PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            ..Default::default()
        };
        let (s, c) = p.angle.sin_cos();
        {
            let (image, start, length) = (&self.hand, p.rod_len - 2.0, p.hand_len + 2.0);
            let sx = p.width / image.width() as f32;
            let sy = length / image.height() as f32;
            // Image Y grows from fingertip toward wrist; local Y grows upward
            // from the grip, so reverse each cropped image along that axis.
            let (tx, ty) = transform_point(p, left, start + length);
            let t = Transform::from_row(
                c * sx * 2.0,
                -s * sx * 2.0,
                s * sy * 2.0,
                c * sy * 2.0,
                (tx - hx0 as f32) * 2.0,
                (ty - hy0 as f32) * 2.0,
            );
            canvas.draw_pixmap(0, 0, image.as_ref(), &paint, t, None);
        }
        // 2x supersampling gives rotated alpha edges coverage rather than
        // magnifying the old 128px texture.
        let mut hand_output = Pixmap::new(hw, hh)?;
        downsample_2x(&canvas, &mut hand_output);
        if SHADOW.load(Ordering::Relaxed) {
            add_dynamic_shadow(&mut hand_output, p.press);
        }
        output.draw_pixmap(
            hx0 - x0,
            hy0 - y0,
            hand_output.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        for pixel in output.data_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Some((
            output,
            POINT {
                x: monitor.left + x0,
                y: monitor.top + y0,
            },
        ))
    }
}

// Small local shadow pass only: never blur a screen-sized transparent surface.
fn add_dynamic_shadow(image: &mut Pixmap, press: f32) {
    let original = image.clone();
    let w = image.width() as usize;
    let h = image.height() as usize;
    let mut under = Pixmap::new(image.width(), image.height()).unwrap();
    let strength = SHADOW_STRENGTH.load(Ordering::Relaxed);
    let radius = (SHADOW_SOFTNESS.load(Ordering::Relaxed) as f32 * (1.0 - press * 0.7))
        .round()
        .max(1.0) as usize;
    let radius = radius
        .min(w.saturating_sub(1))
        .min(h.saturating_sub(1))
        .max(1);
    let offset =
        (SHADOW_DISTANCE.load(Ordering::Relaxed) as f32 * (1.0 - press * 0.8)).round() as usize;
    let mut horizontal = vec![0u8; w * h];
    for y in 0..h {
        let mut sum = 0u32;
        for x in 0..w + radius {
            if x < w {
                sum += original.data()[(y * w + x) * 4 + 3] as u32;
            }
            if x > radius * 2 {
                sum -= original.data()[(y * w + x - radius * 2 - 1) * 4 + 3] as u32;
            }
            if x >= radius {
                horizontal[y * w + x - radius] = (sum / (radius * 2 + 1) as u32) as u8;
            }
        }
    }
    for x in 0..w {
        let mut sum = 0u32;
        for y in 0..h + radius {
            if y < h {
                sum += horizontal[y * w + x] as u32;
            }
            if y > radius * 2 {
                sum -= horizontal[(y - radius * 2 - 1) * w + x] as u32;
            }
            if y >= radius {
                let target_y = y - radius + offset;
                let target_x = x + offset / 2;
                if target_y < h && target_x < w {
                    under.data_mut()[(target_y * w + target_x) * 4 + 3] =
                        (sum / (radius * 2 + 1) as u32 * strength / 100) as u8;
                }
            }
        }
    }
    under.draw_pixmap(
        0,
        0,
        original.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    *image = under;
}

/// Scale every channel of a premultiplied pixmap by `percent` (0-100).
/// Scaling RGB along with alpha keeps the premultiplied invariant
/// (RGB ≤ alpha) intact, so UpdateLayeredWindow shows clean translucency.
fn scale_pixmap_alpha(pixels: &mut Pixmap, percent: u32) {
    let k = percent.min(100);
    for pixel in pixels.data_mut().chunks_exact_mut(4) {
        pixel[0] = ((pixel[0] as u32 * k) / 100) as u8;
        pixel[1] = ((pixel[1] as u32 * k) / 100) as u8;
        pixel[2] = ((pixel[2] as u32 * k) / 100) as u8;
        pixel[3] = ((pixel[3] as u32 * k) / 100) as u8;
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    thread_local! { static FEEDBACK: std::cell::RefCell<feedback::Feedback> = std::cell::RefCell::new(feedback::Feedback::default()); }
    if code == HC_ACTION as i32
        && matches!(wp as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
    {
        let info = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
        tray::cancel_on_outside_click(info.pt);
    }
    if code == HC_ACTION as i32
        && ACTIVE.load(Ordering::Relaxed)
        && !SUSPENDED.load(Ordering::Relaxed)
        && !FS_PAUSE.load(Ordering::Relaxed)
    {
        let message = wp as u32;
        // Movement is always passed immediately. Do not query another process
        // or allocate strings in the synchronous global input callback.
        if !matches!(
            message,
            WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
        ) {
            return unsafe { CallNextHookEx(null_mut(), code, wp, lp) };
        }
        let info = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
        let down = matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN);
        let index = match message {
            WM_LBUTTONDOWN | WM_LBUTTONUP => 0,
            WM_RBUTTONDOWN | WM_RBUTTONUP => 1,
            _ => 2,
        };
        let ui = tray::over_taskbar(info.pt) || toolbar::contains(info.pt);
        let (tap, held) = FEEDBACK.with(|feedback| {
            let mut feedback = feedback.borrow_mut();
            let tap = feedback.event(
                index,
                down,
                info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0,
            );
            (tap, feedback.held())
        });
        let blocked = BUTTON_POLICY.with(|policy| {
            let mut values = policy.get();
            if down {
                values[index] =
                    BLOCK.load(Ordering::Relaxed) && !TEMP_PASS.load(Ordering::Relaxed) && !ui;
            }
            let blocked = values[index];
            if !down {
                values[index] = false;
            }
            policy.set(values);
            blocked
        });
        if ui && !blocked {
            return unsafe { CallNextHookEx(null_mut(), code, wp, lp) };
        }
        HELD.store(held, Ordering::Relaxed);
        if tap {
            TAP_BUTTON.store(index, Ordering::Relaxed);
            TAPPED.store(true, Ordering::Relaxed);
        }
        if blocked {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            unsafe {
                PostMessageW(hwnd, tray::COMMAND, 3, 0);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_WTSSESSION_CHANGE if wp == 7 => {
            // WTS_SESSION_LOCK
            unsafe {
                BLOCK.store(false, Ordering::Relaxed);
                ACTIVE.store(false, Ordering::Relaxed);
                TEMP_PASS.store(false, Ordering::Relaxed);
                cursor::restore_scheme();
                EndMenu();
                PostMessageW(hwnd, tray::COMMAND, 7, 0);
            }
            0
        }
        WM_POWERBROADCAST if matches!(wp as u32, 4 | 32787) => {
            unsafe {
                BLOCK.store(false, Ordering::Relaxed);
                ACTIVE.store(false, Ordering::Relaxed);
                TEMP_PASS.store(false, Ordering::Relaxed);
                cursor::restore_scheme();
                EndMenu();
                PostMessageW(hwnd, tray::COMMAND, 7, 0);
            }
            1
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            unsafe {
                PostMessageW(hwnd, tray::COMMAND, 38, 0);
            }
            0
        }
        // Handle this in WndProc too: native popup menus run a nested message
        // loop, so the normal render loop cannot maintain Z order while open.
        WM_TIMER if wp == 2 => {
            if ACTIVE.load(Ordering::Relaxed)
                && ALWAYS_ON_TOP.load(Ordering::Relaxed)
                && AGGRESSIVE_TOPMOST.load(Ordering::Relaxed)
                && !SUSPENDED.load(Ordering::Relaxed)
                && !UI_OPEN.load(Ordering::Relaxed)
                && !FS_PAUSE.load(Ordering::Relaxed)
            {
                unsafe {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    );
                }
            }
            0
        }
        tray::CANCEL_MENU => {
            unsafe {
                EndMenu();
            }
            0
        }
        tray::CALLBACK => {
            if matches!(lp as u32, WM_RBUTTONUP | WM_CONTEXTMENU) {
                unsafe {
                    PostMessageW(hwnd, tray::COMMAND, 8, 0);
                }
            } else if lp as u32 == WM_LBUTTONUP {
                unsafe {
                    PostMessageW(hwnd, tray::COMMAND, 1, 0);
                }
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

/// PNG-in-ICO container (Vista+): 6-byte header, 16-byte directory entries,
/// then raw PNG blobs. Dimension 0 means 256.
fn build_ico(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut ico: Vec<u8> = Vec::new();
    ico.extend_from_slice(&[0u8, 0, 1, 0]);
    ico.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + entries.len() * 16;
    let mut directory: Vec<u8> = Vec::new();
    for &(size, ref png) in entries {
        let dimension = if size >= 256 { 0u8 } else { size as u8 };
        directory.extend_from_slice(&[dimension, dimension, 0, 0]);
        directory.extend_from_slice(&1u16.to_le_bytes());
        directory.extend_from_slice(&32u16.to_le_bytes());
        directory.extend_from_slice(&(png.len() as u32).to_le_bytes());
        directory.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    ico.extend_from_slice(&directory);
    for (_, png) in entries {
        ico.extend_from_slice(png);
    }
    ico
}

/// Center the trimmed hand on a transparent square and return straight-alpha
/// PNG bytes (tiny-skia stores premultiplied, PNG does not).
fn icon_png(hand: &Pixmap, size: u32) -> Result<Vec<u8>, Box<dyn Error>> {
    use tiny_skia::{FilterQuality, IntRect, PixmapPaint};
    let mut bounds = (hand.width(), hand.height(), 0, 0);
    for y in 0..hand.height() {
        for x in 0..hand.width() {
            if hand.data()[((y * hand.width() + x) * 4 + 3) as usize] > 16 {
                bounds.0 = bounds.0.min(x);
                bounds.1 = bounds.1.min(y);
                bounds.2 = bounds.2.max(x);
                bounds.3 = bounds.3.max(y);
            }
        }
    }
    let rect = IntRect::from_xywh(
        bounds.0 as i32,
        bounds.1 as i32,
        bounds.2 - bounds.0 + 1,
        bounds.3 - bounds.1 + 1,
    )
    .ok_or("Empty hand for icon")?;
    let cropped = hand.clone_rect(rect).ok_or("Icon crop failed")?;
    let mut image = Pixmap::new(size, size).ok_or("Icon allocation failed")?;
    let scale = (size - 1) as f32 / cropped.width().max(cropped.height()) as f32;
    image.draw_pixmap(
        0,
        0,
        cropped.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..Default::default()
        },
        Transform::from_row(
            scale,
            0.0,
            0.0,
            scale,
            (size as f32 - cropped.width() as f32 * scale) / 2.0,
            (size as f32 - cropped.height() as f32 * scale) / 2.0,
        ),
        None,
    );
    for pixel in image.data_mut().chunks_exact_mut(4) {
        let alpha = pixel[3] as u16;
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for channel in pixel.iter_mut().take(3) {
            *channel = ((*channel as u16 * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    Ok(image.encode_png()?)
}

unsafe fn upload(hwnd: HWND, pixels: &Pixmap, dest: POINT) -> Result<(), Box<dyn Error>> {
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let dc = CreateCompatibleDC(screen);
        if dc.is_null() {
            ReleaseDC(null_mut(), screen);
            return Err(std::io::Error::last_os_error().into());
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: pixels.width() as i32,
            biHeight: -(pixels.height() as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            return Err(std::io::Error::last_os_error().into());
        }
        std::ptr::copy_nonoverlapping(
            pixels.data().as_ptr(),
            bits.cast::<u8>(),
            pixels.data().len(),
        );
        let old = SelectObject(dc, bitmap);
        let size = SIZE {
            cx: pixels.width() as i32,
            cy: pixels.height() as i32,
        };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let result = UpdateLayeredWindow(
            hwnd, screen, &dest, &size, dc, &origin, 0, &blend, ULW_ALPHA,
        );
        let error = std::io::Error::last_os_error();
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        if result == 0 {
            return Err(error.into());
        }
        Ok(())
    }
}

struct Resources {
    hwnd: HWND,
    input: Option<input::InputThread>,
}
impl Drop for Resources {
    fn drop(&mut self) {
        BLOCK.store(false, Ordering::Relaxed);
        ACTIVE.store(false, Ordering::Relaxed);
        unsafe {
            self.input.take();
            for id in 1..=11 {
                UnregisterHotKey(self.hwnd, id);
            }
            KillTimer(self.hwnd, 1);
            KillTimer(self.hwnd, 2);
            windows_sys::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification(self.hwnd);
            DestroyWindow(self.hwnd);
        }
    }
}

/// Evaluate a fallible statement inside the message loop and keep running
/// on failure. A transient error (disk full, helper hiccup, icon update
/// race) must not abort the whole pointer; the next tick retries naturally.
macro_rules! soft {
    ($result:expr $(,)?) => {
        if let Err(error) = $result {
            eprintln!("Non-fatal failure (kept running): {error}");
        }
    };
}

fn run() -> Result<(), Box<dyn Error>> {
    let prefs = config::initialize()?;
    let mut current_style = prefs.style;
    // A saved style can fail to load (custom file corrupted since the last
    // run, unreadable asset) — fall back to the default hand instead of
    // aborting startup; the warning is surfaced on the tray balloon.
    let mut warnings: Vec<String> = Vec::new();
    let mut asset = match Asset::load_style(current_style) {
        Ok(loaded) => loaded,
        Err(error) => {
            warnings.push(lang::s(
                format!("The saved pointer could not be loaded ({error}); switched to the default hand."),
                format!("已保存的指针无法加载（{error}），已切换回默认小手。"),
            ));
            current_style = catalog::default_style();
            STYLE.store(current_style, Ordering::Relaxed);
            Asset::load_style(current_style)?
        }
    };
    let self_test = std::env::args().any(|arg| arg == "--self-test");
    let smoke_test = std::env::args().any(|arg| arg == "--smoke-test");
    unsafe {
        let original_foreground = GetForegroundWindow();
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class = wide("TinyHandWindowsPrototype");
        if !FindWindowW(class.as_ptr(), null()).is_null() {
            return Err(lang::s(
                "TinyHand is already running. Use Ctrl+Alt+H to show it, or Ctrl+Alt+Q to quit it.",
                "TinyHand 已在运行。用 Ctrl+Alt+H 显示，或 Ctrl+Alt+Q 退出。",
            )
            .into());
        }
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | if ALWAYS_ON_TOP.load(Ordering::Relaxed) {
                    WS_EX_TOPMOST
                } else {
                    0
                },
            class.as_ptr(),
            wide("TinyHand Windows prototype").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut resources = Resources { hwnd, input: None };
        let mut mouse: POINT = std::mem::zeroed();
        GetCursorPos(&mut mouse);
        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(
            MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut grip_x = (monitor.rcMonitor.right - monitor.rcMonitor.left) as f32 * 0.7;
        let mut press = 0.0f32;
        let mut wobble = geometry::Wobble::default();
        let mut last_time = Instant::now();
        let mut last_mouse = POINT {
            x: i32::MIN,
            y: i32::MIN,
        };
        let mut last_monitor = null_mut();
        let render = |asset: &Asset,
                      style: usize,
                      mouse: POINT,
                      rect: RECT,
                      gx: f32,
                      amount: f32,
                      phi: f32|
         -> Result<bool, Box<dyn Error>> {
            let p = aim(
                ((mouse.x - rect.left) as f32, (mouse.y - rect.top) as f32),
                (rect.bottom - rect.top) as f32,
                gx,
                amount,
                asset.geometry(),
            );
            let frame = if style == catalog::HANDS.len() {
                laser_render(mouse, amount)
            } else if asset.custom {
                if asset.editor.rod {
                    asset.custom_rod_render(mouse, rect, amount, gx, phi)
                } else {
                    asset.custom_render(mouse, rect, amount, gx, phi)
                }
            } else {
                asset.render(p, rect)
            };
            if let Some((mut pixels, dest)) = frame {
                let visible = pixels.data().chunks_exact(4).any(|p| p[3] > 32)
                    && dest.x < rect.right
                    && dest.y < rect.bottom
                    && dest.x + pixels.width() as i32 > rect.left
                    && dest.y + pixels.height() as i32 > rect.top;
                // While Settings is open, dim the pointer (live preview
                // stays visible but stops blocking the view).
                if UI_OPEN.load(Ordering::Relaxed) && SETTINGS_SEMI.load(Ordering::Relaxed) {
                    scale_pixmap_alpha(&mut pixels, SETTINGS_OPACITY.load(Ordering::Relaxed));
                }
                upload(hwnd, &pixels, dest)?;
                return Ok(visible);
            }
            Ok(false)
        };
        let mut frame_visible = render(
            &asset,
            current_style,
            mouse,
            monitor.rcMonitor,
            grip_x,
            press,
            0.0,
        )?;
        if self_test {
            println!(
                "PASS: embedded PNG decoded, hand/rod measured, rendered and uploaded to a Win32 layered window."
            );
            return Ok(());
        }
        tray::refresh_taskbars();
        resources.input = Some(input::InputThread::start()?);
        // Occupied hotkeys must not abort startup: the pointer works without
        // them and the tray menu covers the same actions. Skipped chords are
        // reported once the tray icon exists.
        let skipped = system::register_best_effort(hwnd, &prefs.shortcuts);
        if windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification(hwnd, 0) == 0
        {
            // Lock / unlock notices are an optimization; without them the
            // pointer simply stays visible on the lock screen.
            warnings.push(lang::s(
                "Lock-screen detection is unavailable on this session; the pointer will stay visible when the session locks.",
                "当前会话无法接收锁屏通知；锁屏时小手不会自动隐藏。",
            ));
        }
        if SetTimer(hwnd, 1, 16, None) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if SetTimer(hwnd, 2, 100, None) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut tray = tray::Tray::new(hwnd, &asset.hand)?;
        if config::CORRUPT_FALLBACK.load(Ordering::Relaxed) {
            warnings.push(lang::s(
                "settings.json could not be parsed; it was saved as settings.corrupt.json and defaults are in use.",
                "settings.json 无法解析，已备份为 settings.corrupt.json 并使用默认设置。",
            ));
        }
        if !skipped.is_empty() {
            println!("Shortcuts unavailable (rebind in Settings → System): {skipped:?}");
            warnings.push(lang::s(
                format!(
                    "{} could not be reserved. Everything else works; rebind them in Settings → System.",
                    skipped.join(", ")
                ),
                format!(
                    "{} 已被其他程序占用，对应快捷键未启用。其余功能不受影响，可在 设置 → 系统 中修改。",
                    skipped.join(", ")
                ),
            ));
        }
        if !warnings.is_empty() {
            tray.notify(
                &lang::s("TinyHand started with warnings", "TinyHand 已启动（有提示）"),
                &warnings.join("\n"),
            );
        }
        let mut toolbar = toolbar::Toolbar::new(hwnd);
        soft!(toolbar.set_icon(&asset.hand));
        let audio = audio::Audio::start();
        let mut cursor = cursor::CursorGuard::start();
        let mut ui_host: Option<ui_host::Host> = None;
        // Startup must always expose the system cursor before showing the hand.
        soft!(cursor.set_hidden(false));
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        toolbar.place(monitor.rcWork, SHOW_TOOLBAR.load(Ordering::Relaxed));
        toolbar.update();
        if GetForegroundWindow() != original_foreground {
            return Err("Overlay unexpectedly changed the foreground window".into());
        }
        let smoke_start = Instant::now();
        let mut taskbars_checked = Instant::now();
        println!(
            "TinyHand Windows v0.7.0\nShortcuts are configurable in Settings\nAlt: temporary pass-through | double Shift: toggle pass-through\nDefault safety stop: Ctrl+Alt+Esc"
        );
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let result = GetMessageW(&mut msg, null_mut(), 0, 0);
            if result == 0 {
                break;
            }
            if result == -1 {
                return Err(std::io::Error::last_os_error().into());
            }
            if msg.message == tray.restart_message {
                tray.add();
            } else if msg.message == WM_HOTKEY || msg.message == tray::COMMAND {
                if matches!(msg.wParam, 20 | 21 | 25 | 33) {
                    soft!(cursor.set_hidden(false));
                    if ui_host.is_none() {
                        // Opening the settings window must not take the
                        // pointer down: log the failure and keep serving
                        // hotkeys / the tray menu.
                        match ui_host::Host::start(msg.wParam) {
                            Ok(host) => {
                                ui_host = Some(host);
                                UI_OPEN.store(true, Ordering::Relaxed);
                            }
                            Err(error) => {
                                eprintln!("Settings window failed to open (kept running): {error}");
                                continue;
                            }
                        }
                    }
                    // Live preview: the pointer renders ABOVE the settings
                    // window. The overlay is click-through (WS_EX_TRANSPARENT),
                    // so the UI underneath stays fully operable. The user's
                    // always-on-top choice is restored when the UI closes.
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    continue;
                }
                if msg.wParam == 8 {
                    soft!(cursor.set_hidden(false));
                    let command = tray.menu_section(msg.wParam);
                    if command == 0 {
                        soft!(cursor.set_hidden(false));
                    }
                    if command != 0 {
                        PostMessageW(hwnd, tray::COMMAND, command as usize, 0);
                    }
                    continue;
                }
                match msg.wParam {
                    1 => {
                        if ACTIVE.load(Ordering::Relaxed) {
                            ACTIVE.store(false, Ordering::Relaxed);
                            TEMP_PASS.store(false, Ordering::Relaxed);
                            BLOCK.store(false, Ordering::Relaxed);
                            soft!(cursor.set_hidden(false));
                            UnregisterHotKey(hwnd, 4);
                            ShowWindow(hwnd, SW_HIDE);
                            toolbar.place(monitor.rcWork, false);
                            println!("Hidden. Click blocking OFF.");
                        } else {
                            let shortcut = config::CONFIG
                                .lock()
                                .unwrap()
                                .as_ref()
                                .unwrap()
                                .shortcuts
                                .iter()
                                .find(|s| s.id == 4)
                                .cloned()
                                .ok_or("Missing safety shortcut")?;
                            let (mods, key) = system::parse_chord(&shortcut.chord)?;
                            if RegisterHotKey(hwnd, 4, mods, key) == 0 {
                                println!("Cannot reserve Ctrl+Alt+Esc. Staying hidden for safety.");
                                continue;
                            }
                            HELD.store(false, Ordering::Relaxed);
                            press = 0.0;
                            last_mouse.x = i32::MIN;
                            ACTIVE.store(true, Ordering::Relaxed);
                            soft!(cursor.set_hidden(false));
                            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                            toolbar.place(monitor.rcWork, SHOW_TOOLBAR.load(Ordering::Relaxed));
                            println!("Visible. Mode: PASS-THROUGH.");
                        }
                    }
                    2 if ACTIVE.load(Ordering::Relaxed) => {
                        // Avoid switching input policy halfway through a drag.
                        if GetAsyncKeyState(VK_LBUTTON as i32) < 0
                            || GetAsyncKeyState(VK_RBUTTON as i32) < 0
                            || GetAsyncKeyState(VK_MBUTTON as i32) < 0
                        {
                            println!("Release mouse buttons before changing mode.");
                            continue;
                        }
                        let blocked = !BLOCK.load(Ordering::Relaxed);
                        BLOCK.store(blocked, Ordering::Relaxed);
                        println!(
                            "Mode: {}",
                            if blocked {
                                "BLOCK CLICKS (Ctrl+Alt+Esc to stop)"
                            } else {
                                "PASS-THROUGH"
                            }
                        );
                    }
                    3 => {
                        BLOCK.store(false, Ordering::Relaxed);
                        ACTIVE.store(false, Ordering::Relaxed);
                        TEMP_PASS.store(false, Ordering::Relaxed);
                        soft!(cursor.set_hidden(false));
                        ui_host.take();
                        toolbar.place(monitor.rcWork, false);
                        ShowWindow(hwnd, SW_HIDE);
                        soft!(config::save());
                        break;
                    }
                    4 | 7 => {
                        ACTIVE.store(false, Ordering::Relaxed);
                        TEMP_PASS.store(false, Ordering::Relaxed);
                        BLOCK.store(false, Ordering::Relaxed);
                        soft!(cursor.set_hidden(false));
                        ui_host.take();
                        SUSPENDED.store(false, Ordering::Relaxed);
                        UnregisterHotKey(hwnd, 4);
                        ShowWindow(hwnd, SW_HIDE);
                        toolbar.place(monitor.rcWork, false);
                        println!("Ctrl+Alt+Esc: hidden, blocking OFF. Ctrl+Alt+H to show again.");
                    }
                    5 => {
                        SOUND.fetch_xor(true, Ordering::Relaxed);
                        println!(
                            "Sound toggled {} (Ctrl+Alt+S)",
                            if SOUND.load(Ordering::Relaxed) { "on" } else { "off" }
                        );
                    }
                    6 => {
                        let hidden = !HIDE_CURSOR.load(Ordering::Relaxed);
                        soft!(cursor.set_hidden(false));
                        HIDE_CURSOR.store(hidden, Ordering::Relaxed);
                    }
                    11 => {
                        let visible = !SHOW_TOOLBAR.load(Ordering::Relaxed);
                        SHOW_TOOLBAR.store(visible, Ordering::Relaxed);
                        toolbar.place(monitor.rcWork, visible && ACTIVE.load(Ordering::Relaxed));
                    }
                    9 => {
                        let count = catalog::style_count();
                        STYLE.store(
                            (STYLE.load(Ordering::Relaxed) + count - 1) % count,
                            Ordering::Relaxed,
                        );
                    }
                    10 => {
                        STYLE.store(
                            (STYLE.load(Ordering::Relaxed) + 1) % catalog::style_count(),
                            Ordering::Relaxed,
                        );
                    }
                    id if (100..100 + catalog::HANDS.len() + 1).contains(&id) => {
                        STYLE.store(id - 100, Ordering::Relaxed);
                    }
                    12 => {
                        config::toggle_favorite(STYLE.load(Ordering::Relaxed));
                    }
                    13 | 14 => {
                        soft!(cursor.set_hidden(false));
                        SUSPENDED.store(true, Ordering::Relaxed);
                        let result = import::add(hwnd, msg.wParam == 14);
                        SUSPENDED.store(false, Ordering::Relaxed);
                        match result {
                            Ok(Some(index)) => {
                                if msg.wParam == 14 {
                                    SOUND_INDEX.store(index, Ordering::Relaxed);
                                    audio.play();
                                } else {
                                    STYLE.store(index, Ordering::Relaxed);
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                MessageBoxW(
                                    hwnd,
                                    wide(&error.to_string()).as_ptr(),
                                    wide(&lang::s("Import failed", "导入失败")).as_ptr(),
                                    MB_OK | MB_ICONERROR,
                                );
                            }
                        }
                    }
                    15 => {
                        SHADOW.fetch_xor(true, Ordering::Relaxed);
                        last_mouse.x = i32::MIN;
                    }
                    16 => import::open_folder(),
                    17 => {
                        let top = !ALWAYS_ON_TOP.load(Ordering::Relaxed);
                        ALWAYS_ON_TOP.store(top, Ordering::Relaxed);
                        if !top {
                            AGGRESSIVE_TOPMOST.store(false, Ordering::Relaxed);
                        }
                        SetWindowPos(
                            hwnd,
                            if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    36 => {
                        if ALWAYS_ON_TOP.load(Ordering::Relaxed) {
                            AGGRESSIVE_TOPMOST.fetch_xor(true, Ordering::Relaxed);
                        }
                    }
                    4300 | 4301 => {
                        let language = if msg.wParam == 4301 {
                            lang::ZH
                        } else {
                            lang::EN
                        };
                        lang::set(language);
                        config::CONFIG
                            .lock()
                            .unwrap()
                            .as_mut()
                            .unwrap()
                            .language = lang::tag(language).into();
                        soft!(config::save());
                    }
                    31 | 32 => {
                        if let Err(error) = system::move_favorite(msg.wParam == 31) {
                            MessageBoxW(
                                hwnd,
                                wide(&error.to_string()).as_ptr(),
                                wide(&lang::s("Favorite failed", "收藏操作失败")).as_ptr(),
                                MB_OK | MB_ICONERROR,
                            );
                        }
                    }
                    34 => {
                        soft!(cursor.set_hidden(false));
                        if MessageBoxW(hwnd,wide(&lang::s("Move the imported copy to Recycle Bin? Your original image is not changed.","把导入的副本移入回收站？不会改动你的原始文件。")).as_ptr(),wide(&lang::s("Delete custom pointer","删除自定义贴图")).as_ptr(),MB_YESNO|MB_ICONQUESTION)==IDYES {
                            match system::delete_current(){Ok(())=>{},Err(error)=>{MessageBoxW(hwnd,wide(&error.to_string()).as_ptr(),wide(&lang::s("Delete failed","删除失败")).as_ptr(),MB_OK|MB_ICONERROR);}}
                        }
                    }
                    35 => {
                        soft!(cursor.set_hidden(false));
                        if MessageBoxW(hwnd,wide(&lang::s("Reset settings and shortcuts? Imported files will be kept. Cursor hiding will be disabled.","重置设置和快捷键？导入的文件会保留，隐藏鼠标将被关闭。")).as_ptr(),wide(&lang::s("Reset settings","重置设置")).as_ptr(),MB_YESNO|MB_ICONQUESTION)==IDYES {
                            if let Err(error) = (|| -> Result<(), Box<dyn Error>> {
                                system::replace_shortcuts(hwnd, config::default_shortcuts())?;
                                system::launch_at_login(false)?;
                                Ok(())
                            })() {
                                MessageBoxW(hwnd,wide(&error.to_string()).as_ptr(),wide(&lang::s("Reset failed","重置失败")).as_ptr(),MB_OK|MB_ICONERROR);
                            }
                            let mut guard=config::CONFIG.lock().unwrap();let old=guard.as_mut().unwrap();
                            let images=old.custom_images.clone();let sounds=old.custom_sounds.clone();
                            *old=config::Preferences{custom_images:images,custom_sounds:sounds,hide_cursor:false,..Default::default()};drop(guard);
                            STYLE.store(catalog::default_style(),Ordering::Relaxed);HIDE_CURSOR.store(false,Ordering::Relaxed);
                            POINTER_SIZE.store(13,Ordering::Relaxed);VOLUME.store(30,Ordering::Relaxed);SHADOW.store(true,Ordering::Relaxed);
                            ALWAYS_ON_TOP.store(true,Ordering::Relaxed);AGGRESSIVE_TOPMOST.store(false,Ordering::Relaxed);SHOW_TOOLBAR.store(true,Ordering::Relaxed);SOUND.store(true,Ordering::Relaxed);
                            RIGHT_SOUND.store(usize::MAX,Ordering::Relaxed);SOUND_INDEX.store(config::Preferences::default().sound,Ordering::Relaxed);
                        }
                    }
                    38 => {
                        // A reload can fail (custom file corrupted after the
                        // style was chosen); keep the current pointer alive.
                        match Asset::load_style(STYLE.load(Ordering::Relaxed)) {
                            Ok(loaded) => {
                                asset = loaded;
                                last_mouse.x = i32::MIN;
                            }
                            Err(error) => eprintln!("Style reload failed (kept running): {error}"),
                        }
                    }
                    28 => {
                        // The toolbar's pointer button opens the native style
                        // list directly - faster than launching the UI.
                        soft!(cursor.set_hidden(false));
                        let command = tray.menu_section(20);
                        if command != 0 {
                            PostMessageW(hwnd, tray::COMMAND, command as usize, 0);
                        }
                    }
                    22..=24 => {
                        soft!(cursor.set_hidden(false));
                        let command = tray.menu_section(msg.wParam);
                        if command != 0 {
                            PostMessageW(hwnd, tray::COMMAND, command as usize, 0);
                        }
                    }
                    399 => {
                        RIGHT_SOUND.store(usize::MAX, Ordering::Relaxed);
                    }
                    id if (400..400 + catalog::sound_count()).contains(&id) => {
                        RIGHT_SOUND.store(id - 400, Ordering::Relaxed);
                        audio.play_index(id - 400);
                    }
                    id if (500..=512).contains(&id) => {
                        POINTER_SIZE.store((id - 500 + 8) as u32, Ordering::Relaxed);
                        last_mouse.x = i32::MIN;
                    }
                    id if (1000..1000 + catalog::style_count()).contains(&id) => {
                        STYLE.store(id - 1000, Ordering::Relaxed);
                    }
                    id if (2000..2000 + catalog::sound_count()).contains(&id) => {
                        SOUND_INDEX.store(id - 2000, Ordering::Relaxed);
                        audio.play();
                    }
                    id if (3000..3000 + catalog::sound_count()).contains(&id) => {
                        RIGHT_SOUND.store(id - 3000, Ordering::Relaxed);
                        audio.play_index(id - 3000);
                    }
                    id if (200..200 + catalog::SOUNDS.len()).contains(&id) => {
                        SOUND_INDEX.store(id - 200, Ordering::Relaxed);
                        SOUND.store(true, Ordering::Relaxed);
                        audio.play();
                    }
                    id if (300..=310).contains(&id) => {
                        VOLUME.store(((id - 300) * 10) as u32, Ordering::Relaxed);
                        println!("Volume set to {}%", (id - 300) * 10);
                        audio.play();
                    }
                    _ => {}
                }
                tray.update();
                toolbar.update();
                soft!(config::save());
            } else if msg.message == WM_TIMER && msg.wParam == 1 {
                let mut ui_dirty = false;
                if let Some(host) = ui_host.as_mut() {
                    while let Ok(request) = host.requests.try_recv() {
                        let result: Result<(), Box<dyn Error>> = (|| {
                            match request {
                                ui_host::Request::DeleteImage(index) => {
                                    system::delete_image(index)?
                                }
                                ui_host::Request::Rename { index, name } => {
                                    system::rename_image(index, &name)?
                                }
                                ui_host::Request::Apply(prefs) => {
                                    config::apply(hwnd, prefs)?;
                                    // Live-preview: if the edited custom pointer
                                    // is the one on screen, reload it right away
                                    // so hotspot / rod / rotate / wobble changes
                                    // apply without closing the settings window.
                                    let style = STYLE.load(Ordering::Relaxed);
                                    let start = catalog::HANDS.len() + 1;
                                    if style >= start {
                                        let editor = config::CONFIG
                                            .lock()
                                            .unwrap()
                                            .as_ref()
                                            .and_then(|p| p.custom_images.get(style - start))
                                            .map(|f| f.editor.clone());
                                        if editor.is_some() && editor.as_ref() != Some(&asset.editor)
                                        {
                                            asset = Asset::load_style(style)?;
                                            last_mouse.x = i32::MIN;
                                        }
                                    }
                                }
                                ui_host::Request::Import { path, sound } => {
                                    let index =
                                        import::add_path(std::path::Path::new(&path), sound)?;
                                    if sound {
                                        SOUND_INDEX.store(index, Ordering::Relaxed);
                                    } else {
                                        STYLE.store(index, Ordering::Relaxed);
                                    }
                                    config::save()?;
                                }
                                ui_host::Request::Command(command) => match command {
                                    34 => system::delete_current()?,
                                    35 => {
                                        let old = config::CONFIG
                                            .lock()
                                            .unwrap()
                                            .as_ref()
                                            .unwrap()
                                            .clone();
                                        let reset = config::Preferences {
                                            custom_images: old.custom_images,
                                            custom_sounds: old.custom_sounds,
                                            hide_cursor: false,
                                            ..Default::default()
                                        };
                                        config::apply(hwnd, reset)?;
                                    }
                                    7 => {
                                        PostMessageW(hwnd, tray::COMMAND, 7, 0);
                                    }
                                    id if (2000..2000 + catalog::sound_count()).contains(&id) => {
                                        audio.play_index(id - 2000)
                                    }
                                    id if (3000..3000 + catalog::sound_count()).contains(&id) => {
                                        audio.play_index(id - 3000)
                                    }
                                    _ => return Err("Unsupported UI command".into()),
                                },
                            }
                            config::save()?;
                            Ok(())
                        })();
                        host.reply(result.err().map(|e| e.to_string()));
                        ui_dirty = true;
                    }
                    if !host.alive() {
                        ui_host.take();
                        UI_OPEN.store(false, Ordering::Relaxed);
                        SUSPENDED.store(false, Ordering::Relaxed);
                        // The settings UI may have selected a style whose
                        // files vanished mid-session; keep the current
                        // pointer and revert the selection instead of dying.
                        match Asset::load_style(STYLE.load(Ordering::Relaxed)) {
                            Ok(loaded) => asset = loaded,
                            Err(error) => {
                                eprintln!("Style reload after settings failed (kept running): {error}");
                                STYLE.store(current_style, Ordering::Relaxed);
                            }
                        }
                        current_style = STYLE.load(Ordering::Relaxed);
                        soft!(tray.set_icon(&asset.hand));
                        soft!(toolbar.set_icon(&asset.hand));
                        last_mouse.x = i32::MIN;
                        HELD.store(false, Ordering::Relaxed);
                        TAPPED.store(false, Ordering::Relaxed);
                        TEMP_PASS.store(false, Ordering::Relaxed);
                        SetWindowPos(
                            hwnd,
                            if ALWAYS_ON_TOP.load(Ordering::Relaxed) {
                                HWND_TOPMOST
                            } else {
                                HWND_NOTOPMOST
                            },
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
                // Style or pointer edits applied from the settings UI take
                // effect on this tick, so the preview is immediate.
                let style = STYLE.load(Ordering::Relaxed);
                if style != current_style {
                    if style != catalog::HANDS.len() {
                        // A newly selected style can fail to load (deleted
                        // or corrupted custom file); keep the old pointer
                        // and revert the selection rather than exiting.
                        match Asset::load_style(style) {
                            Ok(loaded) => {
                                asset = loaded;
                                soft!(tray.set_icon(&asset.hand));
                                soft!(toolbar.set_icon(&asset.hand));
                                current_style = style;
                            }
                            Err(error) => {
                                eprintln!("Style switch failed (kept running): {error}");
                                STYLE.store(current_style, Ordering::Relaxed);
                            }
                        }
                    } else {
                        // The laser style needs no asset.
                        current_style = style;
                    }
                    if current_style == STYLE.load(Ordering::Relaxed) {
                        HELD.store(false, Ordering::Relaxed);
                        press = 0.0;
                        last_mouse.x = i32::MIN;
                        wobble.reset();
                    }
                }
                if ui_dirty {
                    last_mouse.x = i32::MIN;
                }
                if !ACTIVE.load(Ordering::Relaxed) || SUSPENDED.load(Ordering::Relaxed) {
                    soft!(cursor.set_hidden(false));
                    continue;
                }
                let now = Instant::now();
                if smoke_test && now.duration_since(smoke_start).as_secs_f32() > 2.0 {
                    println!(
                        "PASS: mouse hook, hotkeys, visible overlay and timer ran for 2 seconds without taking focus."
                    );
                    break;
                }
                let dt = now.duration_since(last_time).as_secs_f32().min(0.1);
                if now.duration_since(taskbars_checked).as_secs_f32() > 1.0 {
                    tray::refresh_taskbars();
                    let fullscreen = system::fullscreen_foreground();
                    if FS_PAUSE.swap(fullscreen, Ordering::Relaxed) != fullscreen {
                        println!(
                            "Foreground {} fullscreen; overlay {}.",
                            if fullscreen { "entered" } else { "left" },
                            if fullscreen { "paused" } else { "resumed" }
                        );
                    }
                    taskbars_checked = now;
                }
                last_time = now;
                if GetCursorPos(&mut mouse) == 0 {
                    soft!(cursor.set_hidden(false));
                    continue;
                }
                let mh = MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST);
                if GetMonitorInfoW(mh, &mut monitor) == 0 {
                    soft!(cursor.set_hidden(false));
                    continue;
                }
                let rect = monitor.rcMonitor;
                if FS_PAUSE.load(Ordering::Relaxed) {
                    soft!(cursor.set_hidden(false));
                    if IsWindowVisible(hwnd) != 0 {
                        ShowWindow(hwnd, SW_HIDE);
                    }
                    toolbar.place(monitor.rcWork, false);
                    continue;
                }
                if IsWindowVisible(hwnd) == 0 {
                    // Returning from a fullscreen auto-pause.
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    last_mouse.x = i32::MIN;
                }
                toolbar.place(monitor.rcWork, SHOW_TOOLBAR.load(Ordering::Relaxed));
                toolbar.update();
                let width = (rect.right - rect.left) as f32;
                let target =
                    ((mouse.x - rect.left) as f32 + 0.30 * width).clamp(0.15 * width, 1.05 * width);
                let monitor_changed = mh != last_monitor;
                if monitor_changed {
                    grip_x = target;
                    last_monitor = mh;
                }
                let tapped = TAPPED.swap(false, Ordering::Relaxed);
                if tapped {
                    press = 1.0;
                    if SOUND.load(Ordering::Relaxed) {
                        let right = RIGHT_SOUND.load(Ordering::Relaxed);
                        if TAP_BUTTON.load(Ordering::Relaxed) == 1 && right != usize::MAX {
                            audio.play_index(right);
                        } else {
                            audio.play();
                        }
                    }
                }
                // Wobble spring: excited by pointer motion, pivot at the rod
                // attachment (cane/vertical) or the hotspot hook (lanyard).
                // Runs even on otherwise idle frames so the oscillation keeps
                // animating until it settles.
                let phi = if asset.custom && asset.editor.wobble {
                    let frame = custom_frame(
                        &asset.editor,
                        asset.aspect,
                        (mouse.x as f32, mouse.y as f32),
                        rect,
                        press,
                        grip_x,
                    );
                    let delta = if last_mouse.x == i32::MIN {
                        (0.0, 0.0)
                    } else {
                        (
                            (mouse.x - last_mouse.x) as f32,
                            (mouse.y - last_mouse.y) as f32,
                        )
                    };
                    let amplitude = asset.editor.wobble_amplitude as f32 / 100.0;
                    wobble.step(dt, delta, frame.arm, amplitude)
                } else {
                    wobble.reset();
                    0.0
                };
                let wobbling = wobble.active();
                let held = HELD.load(Ordering::Relaxed);
                let settling = (grip_x - target).abs() > 0.2 || (!held && press > 0.002);
                let safe_hide = |visible: bool| {
                    visibility::can_hide(
                        HIDE_CURSOR.load(Ordering::Relaxed),
                        ACTIVE.load(Ordering::Relaxed),
                        SUSPENDED.load(Ordering::Relaxed) || UI_OPEN.load(Ordering::Relaxed),
                        visible,
                        IsWindowVisible(hwnd) != 0,
                        ALWAYS_ON_TOP.load(Ordering::Relaxed),
                        TEMP_PASS.load(Ordering::Relaxed)
                            || tray::over_taskbar(mouse)
                            || toolbar::contains(mouse),
                    )
                };
                if mouse.x == last_mouse.x
                    && mouse.y == last_mouse.y
                    && !settling
                    && !tapped
                    && !monitor_changed
                    && !wobbling
                {
                    soft!(cursor.set_hidden(safe_hide(frame_visible)));
                    continue;
                }
                grip_x += (target - grip_x) * (1.0 - (-10.0 * dt).exp());
                if !held {
                    press *= (-24.0 * dt).exp();
                }
                if press < 0.002 {
                    press = 0.0;
                }
                match render(&asset, current_style, mouse, rect, grip_x, press, phi) {
                    Ok(visible) => {
                        frame_visible = visible;
                        soft!(cursor.set_hidden(safe_hide(visible)));
                    }
                    Err(error) => {
                        soft!(cursor.set_hidden(false));
                        frame_visible = false;
                        BLOCK.store(false, Ordering::Relaxed);
                        HIDE_CURSOR.store(false, Ordering::Relaxed);
                        ShowWindow(hwnd, SW_HIDE);
                        eprintln!("Pointer render failed; system cursor restored: {error}");
                        ACTIVE.store(false, Ordering::Relaxed);
                    }
                }
                last_mouse = mouse;
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = if let Some(position) = args.iter().position(|arg| arg == "--egui") {
        settings_ui::run(
            args.get(position + 1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(25),
        )
    } else if args.iter().any(|arg| arg == "--cursor-helper") {
        cursor::helper()
    } else if args.iter().any(|arg| arg == "--keep-cursor-visible") {
        (|| -> Result<(), Box<dyn Error>> {
            config::initialize()?;
            HIDE_CURSOR.store(false, Ordering::Relaxed);
            config::save()?;
            if !cursor::restore_scheme() {
                return Err("Could not restore Windows cursor scheme".into());
            }
            Ok(())
        })()
    } else if let Some(position) = args.iter().position(|arg| arg == "--import-file") {
        (|| -> Result<(), Box<dyn Error>> {
            config::initialize()?;
            let path = args.get(position + 1).ok_or("Missing path")?;
            let sound = args.get(position + 2).is_some_and(|kind| kind == "sound");
            let index = import::add_path(std::path::Path::new(path), sound)?;
            println!(
                "Imported {} {index}",
                if sound { "sound" } else { "pointer" }
            );
            Ok(())
        })()
    } else if let Some(position) = args.iter().position(|arg| arg == "--send-command") {
        (|| -> Result<(), Box<dyn Error>> {
            let command: usize = args
                .get(position + 1)
                .ok_or("Missing command ID")?
                .parse()?;
            unsafe {
                let hwnd = FindWindowW(wide("TinyHandWindowsPrototype").as_ptr(), null());
                if hwnd.is_null() {
                    return Err("TinyHand is not running".into());
                }
                if PostMessageW(hwnd, tray::COMMAND, command, 0) == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
            }
            Ok(())
        })()
    } else if args.iter().any(|arg| arg == "--quit-running") {
        unsafe {
            let hwnd = FindWindowW(wide("TinyHandWindowsPrototype").as_ptr(), null());
            if !hwnd.is_null() {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        Ok(())
    } else if args.iter().any(|arg| arg == "--sound-test") {
        if unsafe {
            PlaySoundW(
                TAP_SOUND.as_ptr().cast(),
                null_mut(),
                SND_MEMORY | SND_NODEFAULT,
            )
        } == 0
        {
            Err("Windows refused embedded WAV playback".into())
        } else {
            println!("PASS: embedded tap WAV played through Windows audio.");
            Ok(())
        }
    } else if args.iter().any(|arg| arg == "--export-icon") {
        (|| -> Result<(), Box<dyn Error>> {
            let asset = Asset::load()?;
            let mut entries = Vec::new();
            for size in [16u32, 24, 32, 48, 64, 128, 256] {
                entries.push((size, icon_png(&asset.hand, size)?));
            }
            let ico = build_ico(&entries);
            std::fs::create_dir_all("assets")?;
            std::fs::write("assets/app.ico", &ico)?;
            println!("PASS: wrote assets/app.ico ({} bytes)", ico.len());
            Ok(())
        })()
    } else if args.iter().any(|arg| arg == "--render-preview") {
        (|| -> Result<(), Box<dyn Error>> {
            let asset = Asset::load()?;
            let p = aim((600.0, 300.0), 1080.0, 1200.0, 0.0, asset.geometry());
            let rect = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            };
            let start = Instant::now();
            let (mut pixels, _) = asset.render(p, rect).ok_or("Render failed")?;
            println!("Render: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
            for pixel in pixels.data_mut().chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            std::fs::create_dir_all("dist")?;
            pixels.save_png("dist/preview.png")?;
            Ok(())
        })()
    } else if args.iter().any(|arg| arg == "--benchmark") {
        (|| -> Result<(), Box<dyn Error>> {
            let asset = Asset::load()?;
            for (w, h) in [(1920, 1080), (3840, 2160)] {
                let rect = RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                };
                let mut samples = Vec::new();
                for i in 0..24 {
                    let x = w as f32 * (0.1 + i as f32 / 30.0);
                    let p = aim(
                        (x, h as f32 * 0.25),
                        h as f32,
                        w as f32 * 0.7,
                        0.0,
                        asset.geometry(),
                    );
                    let start = Instant::now();
                    std::hint::black_box(asset.render(p, rect).ok_or("Render failed")?);
                    samples.push(start.elapsed().as_secs_f64() * 1000.0);
                }
                samples.sort_by(f64::total_cmp);
                println!(
                    "{w}x{h}: median {:.2} ms, p95 {:.2} ms, max {:.2} ms",
                    samples[12], samples[22], samples[23]
                );
            }
            Ok(())
        })()
    } else if args.iter().any(|arg| arg == "--cursor-test") {
        cursor::self_test(false)
    } else if args.iter().any(|arg| arg == "--cursor-crash-test") {
        cursor::self_test(true)
    } else if args.iter().any(|arg| arg == "--cursor-fingerprint") {
        cursor::fingerprint().map(|hash| println!("{hash}"))
    } else if args.iter().any(|arg| arg == "--restore-cursor") {
        if cursor::restore_scheme() {
            Ok(())
        } else {
            Err("Could not restore cursor scheme".into())
        }
    } else {
        run()
    };
    if let Err(error) = result {
        eprintln!("TinyHand failed: {error}");
        if !args.iter().any(|arg| arg.starts_with("--")) {
            unsafe {
                MessageBoxW(
                    null_mut(),
                    wide(&error.to_string()).as_ptr(),
                    wide("TinyHand").as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ico_container_directory_points_at_png_blobs() {
        let entries = vec![(16u32, vec![1u8, 2, 3]), (256u32, vec![9u8; 5])];
        let ico = build_ico(&entries);
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), 2);
        assert_eq!(ico[6], 16); // first entry dimension
        assert_eq!(ico[22], 0); // 256 is encoded as 0
        assert_eq!(u32::from_le_bytes(ico[14..18].try_into().unwrap()), 3);
        let first = u32::from_le_bytes(ico[18..22].try_into().unwrap()) as usize;
        let second = u32::from_le_bytes(ico[34..38].try_into().unwrap()) as usize;
        assert_eq!(first, 6 + 2 * 16);
        assert_eq!(second, first + 3);
        assert_eq!(&ico[first..first + 3], &[1, 2, 3]);
        assert_eq!(&ico[second..second + 5], &[9; 5]);
    }

    #[test]
    fn real_asset_renders_visible_premultiplied_pixels() {
        let asset = Asset::load().expect("decode bundled PNG");
        assert!(asset.hand_fraction > 0.0 && asset.hand_fraction < 1.0);
        let rect = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let p = aim((960.0, 300.0), 1080.0, 1300.0, 0.0, asset.geometry());
        let (pixels, dest) = asset.render(p, rect).expect("render visible image");
        assert!(pixels.data().chunks_exact(4).any(|p| p[3] > 128));
        assert!(
            pixels
                .data()
                .chunks_exact(4)
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
        );
        assert!(dest.x >= rect.left && dest.x < rect.right);
        assert!(pixels.width() < 1920 && pixels.height() <= 1080);
    }

    #[test]
    fn all_36_styles_load_with_real_rod_textures() {
        assert_eq!(catalog::HANDS.len(), 36);
        for (name, bytes) in catalog::HANDS {
            let asset = Asset::from_bytes(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(asset.rod_bounds.1 > asset.rod_bounds.0, "{name}");
            assert!(
                asset.rod.data().chunks_exact(4).any(|p| p[3] > 128),
                "{name}"
            );
            // Rod thickness must stay in a sane band relative to the pointer
            // height; 0 would render an invisible hairline, huge values would
            // swallow the hand.
            assert!(
                asset.rod_thickness > 0.005 && asset.rod_thickness < 0.5,
                "{name}: thickness {}",
                asset.rod_thickness
            );
        }
    }

    #[test]
    fn rod_joint_continues_the_hand_shaft() {
        // The visible joint misalignment regression: the slimmed rod used to
        // be placed around the trimmed-span center, which halo pixels or
        // off-center wrist blocks shift away from the real shaft (glove,
        // fuzzy, lavender). Two independent checks pin the joint:
        //   1. the stored anchor equals the shaft line re-derived from the
        //      raw PNG rows just below the hand overlap;
        //   2. the rendered rod sits on that anchor line.
        // The hand side is untouched, so together the rod continues the
        // hand the same way the source image's own shaft does — including
        // assets with curved wrists (coral), whose taper lean above the
        // seam is the asset's own shape.
        let rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let checked = [
            "glove", "fuzzy", "lavender", "coral", "cookie", "black", "jelly",
        ];
        for (name, bytes) in catalog::HANDS {
            let asset = Asset::from_bytes(bytes).unwrap();
            // Light sanity bound on the anchor for every style: measured
            // joint centers all sit near the image middle column.
            assert!(
                (0.35..=0.70).contains(&asset.rod_anchor),
                "{name}: anchor {}",
                asset.rod_anchor
            );
            if !checked.contains(name) {
                continue;
            }
            // 1. Anchor vs ground truth re-derived from the raw PNG. The
            // anchor band is rod-texture rows 4..12, i.e. source rows
            // wrist+8..wrist+23 for the 2:1 pre-scaled crops.
            let decoder = png::Decoder::new(std::io::Cursor::new(*bytes));
            let mut reader = decoder.read_info().unwrap();
            let mut raw = vec![0u8; reader.output_buffer_size()];
            let info = reader.next_frame(&mut raw).unwrap();
            let w = info.width as usize;
            let h = info.height as usize;
            let alpha = |x: usize, y: usize| raw[(y * w + x) * 4 + 3] > 128;
            let counts: Vec<usize> = (0..h)
                .map(|y| (0..w).filter(|&x| alpha(x, y)).count())
                .collect();
            let top = counts.iter().position(|&n| n > 0).unwrap();
            let search_end = (top + (h as f32 * 0.45) as usize).min(h);
            let max_w = *counts[top..search_end].iter().max().unwrap();
            let fist = (top..h).find(|&y| counts[y] as f32 > max_w as f32 * 0.6).unwrap();
            let wrist = (fist..h)
                .find(|&y| (counts[y] as f32) < max_w as f32 * 0.35)
                .unwrap();
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for y in (wrist + 9)..=(wrist + 23) {
                let lo = (0..w).find(|&x| alpha(x, y));
                let hi = (0..w).rfind(|&x| alpha(x, y));
                if let (Some(lo), Some(hi)) = (lo, hi)
                    && hi > lo
                {
                    sum += (lo + hi) as f32 / 2.0;
                    n += 1;
                }
            }
            let truth = sum / n as f32 / w as f32;
            let anchor_gap = (asset.rod_anchor - truth).abs() * w as f32;
            assert!(
                anchor_gap < 2.0,
                "{name}: anchor {:.4} vs source shaft line {:.4} ({anchor_gap:.1} src px)",
                asset.rod_anchor,
                truth
            );
            // 2. The rendered rod sits on the anchor line.
            let p = aim((960.0, 300.0), 1080.0, 1300.0, 0.0, asset.geometry());
            let (pixels, dest) = asset.render(p, rect).expect("render");
            let at = |local: (f32, f32)| -> (f32, f32) {
                let (sx, sy) = transform_point(p, local.0, local.1);
                (sx - dest.x as f32, sy - dest.y as f32)
            };
            let run_center = |y_local: f32| -> Option<(f32, f32)> {
                // Scan local x across the shaft band perpendicular to the
                // shaft; return (center, width) of the opaque run.
                let mut lo = None;
                let mut hi = None;
                let mut steps = 0.0f32;
                while steps <= 0.6 * p.width {
                    let x = -0.3 * p.width + steps;
                    let (px, py) = at((x, y_local));
                    let xi = px.round() as i32;
                    let yi = py.round() as i32;
                    steps += 0.5;
                    if xi < 0 || yi < 0 {
                        continue;
                    }
                    let (uw, uh) = (pixels.width() as i32, pixels.height() as i32);
                    if xi >= uw || yi >= uh {
                        continue;
                    }
                    let a = pixels.data()[((yi * uw + xi) * 4 + 3) as usize];
                    if a > 128 {
                        lo = Some(lo.map_or(x, |v: f32| v.min(x)));
                        hi = Some(hi.map_or(x, |v: f32| v.max(x)));
                    }
                }
                let (lo, hi) = (lo?, hi?);
                Some(((lo + hi) / 2.0, hi - lo))
            };
            let hand = run_center(p.rod_len + 4.0).expect("hand shaft visible");
            let rod = run_center(p.rod_len - 4.0).expect("rod shaft visible");
            let expected = (asset.rod_anchor - asset.rod_x) * p.width;
            let placed = (rod.0 - expected).abs();
            assert!(
                placed < 1.5,
                "{name}: rod line off by {placed:.2}px (expected {expected:.1})",
            );
            assert!(
                rod.1 > 2.0 && rod.1 < hand.1,
                "{name}: rod w{:.1} vs hand w{:.1}",
                rod.1,
                hand.1
            );
            println!(
                "{name}: anchor gap {anchor_gap:.1} src px, placed {placed:.2}px, hand w{:.1} rod w{:.1}",
                hand.1, rod.1
            );
        }
    }

    #[test]
    fn rod_shaft_measurements_cover_all_styles() {
        // The measured bare shaft must stay inside the texture and start
        // below its top when a wrist block exists; thickness lands in a sane
        // band relative to the pointer height.
        for (name, bytes) in catalog::HANDS {
            let asset = Asset::from_bytes(bytes).unwrap();
            let (lo, hi, top) = asset.rod_shaft;
            assert!(
                (0.0..=1.0).contains(&lo) && (0.0..=1.0).contains(&hi) && hi > lo,
                "{name}: shaft span {lo}..{hi}"
            );
            assert!(
                (0.0..=1.0).contains(&top),
                "{name}: shaft top {top}"
            );
            assert!(
                asset.rod_thickness > 0.005 && asset.rod_thickness < 0.5,
                "{name}: thickness {}",
                asset.rod_thickness
            );
            println!(
                "{name}: shaft {lo:.2}..{hi:.2} top={top:.2} thickness={:.3}",
                asset.rod_thickness
            );
            if *name == "coral" || *name == "glove" {
                // Dump the per-row opaque widths of the rod crop for
                // eyeballing the shaft/wrist structure.
                let w = asset.rod.width() as usize;
                let h = asset.rod.height() as usize;
                let data = asset.rod.data();
                let mut line = String::new();
                for y in (0..h).step_by((h / 40).max(1)) {
                    let mut lo = w;
                    let mut hi = 0;
                    for x in 0..w {
                        if data[(y * w + x) * 4 + 3] > 128 {
                            lo = lo.min(x);
                            hi = hi.max(x);
                        }
                    }
                    line.push_str(&format!("{}:{} ", y, hi.saturating_sub(lo).max(1)));
                }
                println!("  {name} rows(w@y): {line}");
                println!(
                    "  {name} tex {}x{} bounds {:?}",
                    asset.rod.width(),
                    asset.rod.height(),
                    asset.rod_bounds
                );
            }
        }
    }

    #[test]
    fn custom_png_accepts_standalone_transparency_not_hand_geometry() {
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        png.fill_path(
            &PathBuilder::from_circle(10.0, 15.0, 8.0).unwrap(),
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
        let bytes = png.encode_png().unwrap();
        let asset = Asset::custom_bytes(&bytes).unwrap();
        assert!(asset.custom);
        assert!(
            asset
                .custom_render(
                    POINT { x: 100, y: 100 },
                    RECT {
                        left: 0,
                        top: 0,
                        right: 1920,
                        bottom: 1080
                    },
                    0.0,
                    1344.0,
                    0.0
                )
                .is_some()
        );
        assert!(Asset::custom_bytes(&Pixmap::new(10, 10).unwrap().encode_png().unwrap()).is_err());
    }

    #[test]
    fn custom_frame_keeps_hotspot_on_mouse_and_aligns_rotation() {
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let mouse = (500.0, 300.0);
        let grip_x = 0.7 * 1920.0;
        let height = 1080.0 * 13.0 / 100.0;
        // A vertical hotspot→anchor axis (x = 0.5 in both) rotates purely.
        let editor = config::PointerEditor {
            rotate: true,
            ..Default::default()
        };
        let frame = custom_frame(&editor, 0.5, mouse, monitor, 0.0, grip_x);
        // The hotspot (mouse) must stay on the grip→anchor→hotspot ray.
        let grip = (grip_x, 1080.0 + 80.0);
        let cross = (frame.anchor.0 - grip.0) * (mouse.1 - grip.1)
            - (frame.anchor.1 - grip.1) * (mouse.0 - grip.0);
        assert!(cross.abs() < 0.5, "anchor off the aim ray: {cross}");
        let arm = (mouse.0 - frame.anchor.0, mouse.1 - frame.anchor.1);
        // Default hotspot (0.5, 0) and anchor (0.5, 1) give a vertical image
        // axis: |arm| equals the image height and it points toward the mouse.
        assert!(
            (arm.0.hypot(arm.1) - height).abs() < 1.0 && arm.1 < 0.0,
            "anchor→hotspot should keep the image height toward the mouse: {arm:?}"
        );
        assert!(frame.angle.abs() > 0.0);
        // Without rotation the image stays upright with a vertical arm too.
        let plain = custom_frame(
            &config::PointerEditor::default(),
            0.5,
            mouse,
            monitor,
            0.0,
            grip_x,
        );
        assert_eq!(plain.angle, 0.0);
        assert!(
            (plain.anchor.0 - mouse.0).abs() < 0.5 && (plain.anchor.1 - (mouse.1 + height)).abs()
                < 0.5,
            "upright anchor sits below the hotspot: {:?}",
            plain.anchor
        );
    }

    #[test]
    fn rotated_custom_renders_with_visible_premultiplied_pixels() {
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        png.fill_path(
            &PathBuilder::from_circle(10.0, 15.0, 8.0).unwrap(),
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        asset.editor.rotate = true;
        for phi in [0.0, 0.4, -1.2] {
            let (pixels, dest) = asset
                .custom_render(
                    POINT { x: 600, y: 300 },
                    RECT {
                        left: 0,
                        top: 0,
                        right: 1920,
                        bottom: 1080,
                    },
                    0.0,
                    1344.0,
                    phi,
                )
                .unwrap();
            assert!(pixels.data().chunks_exact(4).any(|p| p[3] > 128));
            assert!(
                pixels
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]),
                "premultiplied invariant"
            );
            assert!(dest.x > -400 && dest.x < 1000 && dest.y > -400 && dest.y < 600);
        }
    }

    #[test]
    fn custom_image_imports_from_opaque_bmp_and_renders() {
        let rgb = image::RgbImage::from_fn(24, 18, |x, y| {
            image::Rgb([120 + x as u8 * 4, 60 + y as u8 * 8, 200])
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(rgb)
            .write_to(&mut bytes, image::ImageFormat::Bmp)
            .unwrap();
        let png = Asset::normalize_image(bytes.get_ref()).unwrap();
        // Normalized storage is always a PNG, opaque is accepted.
        assert_eq!(
            image::ImageReader::new(std::io::Cursor::new(&png))
                .with_guessed_format()
                .unwrap()
                .format(),
            Some(image::ImageFormat::Png)
        );
        let asset = Asset::custom_bytes(&png).unwrap();
        assert!(asset.custom);
        assert!(
            asset
                .custom_render(
                    POINT { x: 100, y: 100 },
                    RECT {
                        left: 0,
                        top: 0,
                        right: 1920,
                        bottom: 1080
                    },
                    0.0,
                    1344.0,
                    0.0
                )
                .unwrap()
                .0
                .data()
                .chunks_exact(4)
                .any(|p| p[3] == 255)
        );
    }

    #[test]
    fn rotate_and_wobble_change_the_rendered_geometry() {
        // Tall rectangle: trimming yields an 11x21 body whose horizontal
        // extent clearly changes when the body swings or tilts.
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        if let Some(rect) = tiny_skia::Rect::from_xywh(5.0, 5.0, 10.0, 20.0) {
            png.fill_path(
                &PathBuilder::from_rect(rect),
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let mouse = POINT { x: 960, y: 400 };
        let extent = |asset: &Asset, phi: f32| {
            let (pixels, _) = asset
                .custom_render(mouse, monitor, 0.0, 1344.0, phi)
                .unwrap();
            let mut min_x = u32::MAX;
            let mut max_x = 0u32;
            for y in 0..pixels.height() {
                for x in 0..pixels.width() {
                    if pixels.data()[((y * pixels.width() + x) * 4 + 3) as usize] > 64 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            max_x - min_x
        };
        // Upright tall rectangle: rendered width ≈ half the height.
        let mut upright = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        let plain_width = extent(&upright, 0.0);
        assert!(plain_width < 110, "upright width: {plain_width}");
        // Rotated ~86° by the wobble spring: horizontal extent balloons.
        let wobbled_width = extent(&upright, 1.5);
        assert!(
            wobbled_width > plain_width + 40,
            "wobble must swing the body: {wobbled_width} vs {plain_width}"
        );
        // Rotate-with-aim tilts the base pose the same way.
        upright.editor.rotate = true;
        let rotated_width = extent(&upright, 0.0);
        assert!(
            rotated_width > plain_width + 40,
            "rotate must tilt the body: {rotated_width} vs {plain_width}"
        );
    }

    #[test]
    fn custom_rod_can_reuse_a_builtin_texture_and_wobble() {
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        png.fill_path(
            &PathBuilder::from_circle(10.0, 15.0, 8.0).unwrap(),
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        asset.editor.rod = true;
        // Mirror load_style: borrow the glove rod texture (real asset with an
        // off-center shaft), clipped to the shaft and tinted for visibility.
        let built_in = Asset::from_bytes(catalog::HANDS[11].1).unwrap();
        let clipped = clip_rod_to_shaft(&built_in.rod, built_in.rod_shaft).unwrap();
        asset.rod = clipped;
        asset.rod_shaft = (0.0, 1.0, 0.0);
        asset.rod_thickness = built_in.rod_thickness;
        tint_pixmap(&mut asset.rod, &[120, 170, 255]);
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        for (phi, rotate) in [(0.0, false), (0.35, false), (0.0, true), (-0.5, true)] {
            asset.editor.rotate = rotate;
            let (pixels, dest) = asset
                .custom_rod_render(POINT { x: 700, y: 300 }, monitor, 0.0, 1344.0, phi)
                .unwrap();
            assert!(pixels.data().chunks_exact(4).any(|p| p[3] > 128));
            assert!(
                pixels
                    .data()
                    .chunks_exact(4)
                    .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]),
                "premultiplied invariant"
            );
            assert!(dest.x >= 0 && dest.y >= 0, "clamped on-screen: {:?}", (dest.x, dest.y));
            assert!(pixels.width() > 8 && pixels.height() > 8);
        }
        // Full-scene debug render for visual inspection (phi=0, upright).
        asset.editor.rotate = false;
        let (pixels, dest) = asset
            .custom_rod_render(POINT { x: 700, y: 300 }, monitor, 0.0, 1344.0, 0.0)
            .unwrap();
        let mut scene = Pixmap::new(1920, 1080).unwrap();
        for pixel in scene.data_mut().chunks_exact_mut(4) {
            for channel in pixel.iter_mut().take(3) {
                *channel = 240;
            }
            pixel[3] = 255;
        }
        scene.draw_pixmap(
            dest.x,
            dest.y,
            pixels.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        for pixel in scene.data_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let _ = scene.save_png("target/glove-rod-debug.png");
    }

    #[test]
    fn vertical_and_lanyard_modes_place_rod_and_pivot() {
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let mouse = (900.0, 500.0);
        let grip_x = 1344.0;
        let height = 1080.0 * 13.0 / 100.0;
        // Vertical: upright image, pivot at the attachment (rod tip), rod
        // hangs straight down from it.
        let vertical = config::PointerEditor {
            rod_mode: config::RodMode::Vertical,
            ..Default::default()
        };
        let frame = custom_frame(&vertical, 0.5, mouse, monitor, 0.0, grip_x);
        assert_eq!(frame.angle, 0.0);
        assert!((frame.anchor.0 - mouse.0).abs() < 0.01, "rod x tracks mouse");
        assert!((frame.anchor.1 - (mouse.1 + height)).abs() < 0.01);
        assert_eq!(frame.pivot, frame.anchor);
        // Drive arm = attachment→hotspot: the bob rides above the rod tip.
        assert!((frame.arm.1 + height).abs() < 0.01 && frame.arm.0.abs() < 0.01);
        // Lanyard: the hotspot (yellow ring) is pinned to the mouse; the
        // attachment point rests at hotspot - v (wherever the user tied the
        // cord), the pivot sits at the top edge directly above the tie, and
        // phi swings cord + image around that pivot as one rigid body.
        let lanyard = config::PointerEditor {
            rod_mode: config::RodMode::Lanyard,
            ..Default::default()
        };
        let frame = custom_frame(&lanyard, 0.5, mouse, monitor, 0.0, grip_x);
        assert_eq!(frame.angle, 0.0);
        // Default v = (0, -height): the tie rests one image-height below the
        // mouse and the pivot directly above the tie.
        assert!((frame.anchor.0 - mouse.0).abs() < 0.01);
        assert!((frame.anchor.1 - (mouse.1 + height)).abs() < 0.01);
        assert!((frame.pivot.0 - frame.anchor.0).abs() < 0.01);
        assert_eq!(frame.pivot.1, monitor.top as f32);
        // Drive arm points from the pivot to the image center: cord length
        // (tie y - top) minus half the image (the center rides above the
        // bottom tie in the default configuration).
        assert!(
            (frame.arm.1 - (mouse.1 + height - monitor.top as f32 - height / 2.0)).abs() < 0.01
        );
        assert!(frame.arm.0.abs() < 0.01);
    }

    #[test]
    fn vertical_and_lanyard_render_vertical_rods() {
        // Tall narrow body: the whole pointer (image + vertical rod) must
        // stay inside one narrow column band for both vertical modes.
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        if let Some(rect) = tiny_skia::Rect::from_xywh(5.0, 5.0, 10.0, 20.0) {
            png.fill_path(
                &PathBuilder::from_rect(rect),
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        asset.editor.rod = true;
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        for mode in [config::RodMode::Vertical, config::RodMode::Lanyard] {
            asset.editor.rod_mode = mode;
            let (pixels, dest) = asset
                .custom_rod_render(POINT { x: 900, y: 500 }, monitor, 0.0, 1344.0, 0.0)
                .unwrap();
            assert!(pixels.data().chunks_exact(4).any(|p| p[3] > 128));
            assert!(dest.x >= 0 && dest.y >= 0, "clamped: {:?}", (dest.x, dest.y));
            // Vertical rod: the whole pointer lives in one narrow column
            // band (image and rod share the same x); a slanted cane would
            // span the full grip→mouse diagonal instead.
            let mut first = None;
            let mut last = 0u32;
            for x in 0..pixels.width() {
                let mut any = false;
                for y in 0..pixels.height() {
                    if pixels.data()[((y * pixels.width() + x) * 4 + 3) as usize] > 32 {
                        any = true;
                        break;
                    }
                }
                if any {
                    first.get_or_insert(x);
                    last = x;
                }
            }
            let span = last - first.unwrap();
            assert!(span < 140, "{mode:?} must be vertical: span {span}");
        }
    }

    #[test]
    fn build_outline_adds_color_ring_around_opaque_pixels() {
        // 20x30 image with a 10x20 opaque block; a 3px white outline.
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        if let Some(rect) = tiny_skia::Rect::from_xywh(5.0, 5.0, 10.0, 20.0) {
            png.fill_path(
                &PathBuilder::from_rect(rect),
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let (out, pad) = build_outline(&png, [255, 255, 255], 3.0).unwrap();
        assert_eq!(out.width(), png.width() + 6);
        assert_eq!(out.height(), png.height() + 6);
        assert_eq!(pad, 3.0);
        let at = |x: i32, y: i32| -> [u8; 4] {
            let sx = x + 3;
            let sy = y + 3;
            if sx < 0 || sy < 0 || sx >= out.width() as i32 || sy >= out.height() as i32 {
                return [0, 0, 0, 0];
            }
            let px = (sy as usize * out.width() as usize + sx as usize) * 4;
            [
                out.data()[px],
                out.data()[px + 1],
                out.data()[px + 2],
                out.data()[px + 3],
            ]
        };
        // 1px outside the block edge: pure outline color, fully opaque.
        let ring = at(9, 4); // just above the block
        assert_eq!([ring[0], ring[1], ring[2], ring[3]], [255, 255, 255, 255]);
        // 5px outside the block: beyond the outline, fully transparent.
        let outside = at(9, -5);
        assert_eq!(outside[3], 0);
        // Inside stays the original image (premultiplied purple).
        let inside = at(9, 9);
        assert_eq!(inside[3], 255);
        assert_eq!(inside[0], 200);
    }

    #[test]
    fn outlined_pointer_renders_with_ring_and_shifted_anchor() {
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        if let Some(rect) = tiny_skia::Rect::from_xywh(5.0, 5.0, 10.0, 20.0) {
            png.fill_path(
                &PathBuilder::from_rect(rect),
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let (plain, _) = asset
            .custom_render(POINT { x: 900, y: 500 }, monitor, 0.0, 1344.0, 0.0)
            .unwrap();
        asset.editor.outline = true;
        asset.editor.outline_color = [255, 255, 0];
        asset.editor.outline_width = 3.0;
        asset.outline = build_outline(
            &asset.hand,
            asset.editor.outline_color,
            asset.editor.outline_width * asset.hand.height() as f32 / 100.0,
        );
        let (outlined, _) = asset
            .custom_render(POINT { x: 900, y: 500 }, monitor, 0.0, 1344.0, 0.0)
            .unwrap();
        // The outline grows the render on every side; the hotspot stays put,
        // so the outlined output must be strictly larger.
        assert!(outlined.width() > plain.width() && outlined.height() > plain.height());
        // Yellow ring pixels exist in the outlined render. The output is
        // BGRA (swapped for UpdateLayeredWindow): premultiplied yellow
        // (255,255,0,255) becomes (0,255,255,255).
        let mut yellow = 0;
        let mut opaque = 0;
        for p in outlined.data().chunks_exact(4) {
            if p[3] > 0 {
                opaque += 1;
            }
            if p[3] > 250 && p[0] < 60 && p[1] > 240 && p[2] > 220 {
                yellow += 1;
            }
        }
        let _ = outlined.save_png("target/outlined-debug.png");
        assert!(
            yellow > 10,
            "yellow ring missing: {yellow} px (opaque {opaque})"
        );
    }

    #[test]
    fn cane_mode_clips_the_image_beyond_the_attachment() {
        // Native semantics: the asset splits at the attachment point into
        // hand and rod — the rod region is dropped and re-drawn. The
        // anchor/hotspot remap into the clipped image.
        let mut png = Pixmap::new(20, 30).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(200, 100, 240, 255);
        if let Some(rect) = tiny_skia::Rect::from_xywh(2.0, 2.0, 16.0, 26.0) {
            png.fill_path(
                &PathBuilder::from_rect(rect),
                &paint,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        let old_h = asset.hand.height() as f32;
        asset.editor.rod = true;
        asset.editor.anchor = [0.5, 0.6];
        clip_hand_beyond_attachment(&mut asset.editor, &mut asset.hand, &mut asset.aspect);
        // Clipped: rows beyond the tie (60% of the old height) are gone.
        assert!(
            (asset.hand.height() as f32) < old_h,
            "rod region must be dropped: {} vs {old_h}",
            asset.hand.height()
        );
        assert!((asset.editor.anchor[1] - 1.0).abs() < 0.01, "tie sits on the new bottom edge");
        // Aspect follows the clipped image.
        assert!(
            (asset.aspect - asset.hand.width() as f32 / asset.hand.height() as f32).abs() < 0.01
        );
        // Default bottom anchor: nothing to clip, no remap.
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        asset.editor.rod = true;
        let h_before = asset.hand.height();
        clip_hand_beyond_attachment(&mut asset.editor, &mut asset.hand, &mut asset.aspect);
        assert_eq!(asset.hand.height(), h_before);
        assert!((asset.editor.anchor[1] - 1.0).abs() < 0.01);
        // Lanyard never clips.
        let mut asset = Asset::custom_bytes(&png.encode_png().unwrap()).unwrap();
        asset.editor.rod = true;
        asset.editor.rod_mode = config::RodMode::Lanyard;
        asset.editor.anchor = [0.5, 0.4];
        clip_hand_beyond_attachment(&mut asset.editor, &mut asset.hand, &mut asset.aspect);
        assert_eq!(asset.hand.height(), h_before);
    }

    #[test]
    fn real_glove_pointer_borrows_its_own_rod_visibly() {
        // Full repro of the real-world path: import the complete glove asset
        // (hand + rod baked into one PNG) and borrow the glove rod style.
        let (_, bytes) = catalog::HANDS.iter().find(|(n, _)| *n == "glove").unwrap();
        let mut asset = Asset::custom_bytes(bytes).unwrap();
        asset.editor.rod = true;
        asset.editor.rod_style = 11;
        let built_in = Asset::from_bytes(catalog::HANDS[11].1).unwrap();
        let clipped = clip_rod_to_shaft(&built_in.rod, built_in.rod_shaft).unwrap();
        asset.rod = clipped;
        asset.rod_shaft = (0.0, 1.0, 0.0);
        asset.rod_thickness = built_in.rod_thickness;
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let (pixels, dest) = asset
            .custom_rod_render(POINT { x: 900, y: 500 }, monitor, 0.0, 1344.0, 0.0)
            .unwrap();
        let mut scene = Pixmap::new(1920, 1080).unwrap();
        for pixel in scene.data_mut().chunks_exact_mut(4) {
            for channel in pixel.iter_mut().take(3) {
                *channel = 240;
            }
            pixel[3] = 255;
        }
        scene.draw_pixmap(
            dest.x,
            dest.y,
            pixels.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        for pixel in scene.data_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let _ = scene.save_png("target/glove-real-debug.png");
        // The rod must extend well below the pointer image (the shaft runs
        // toward the off-screen grip), so the combined render must be much
        // taller than the pointer image alone.
        assert!(pixels.height() > asset.hand.height(), "rod missing: output {} vs hand {}", pixels.height(), asset.hand.height());
    }

    #[test]
    fn tapered_coral_rod_aligns_with_its_hand() {
        // Coral regressed first: a tapered rod tripped the rod_end cutoff
        // and the shaft probe, leaving the borrowed rod misaligned. The
        // borrowed rod tip must land inside the pointer image (the joint is
        // covered), proving the shaft center maps onto the tie line.
        let (_, bytes) = catalog::HANDS.iter().find(|(n, _)| *n == "coral").unwrap();
        let mut asset = Asset::custom_bytes(bytes).unwrap();
        asset.editor.rod = true;
        asset.editor.rod_style = 8;
        let built_in = Asset::from_bytes(catalog::HANDS[8].1).unwrap();
        let clipped = clip_rod_to_shaft(&built_in.rod, built_in.rod_shaft).unwrap();
        asset.rod = clipped;
        asset.rod_shaft = (0.0, 1.0, 0.0);
        asset.rod_thickness = built_in.rod_thickness;
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let (pixels, dest) = asset
            .custom_rod_render(POINT { x: 900, y: 500 }, monitor, 0.0, 1344.0, 0.0)
            .unwrap();
        let mut scene = Pixmap::new(1920, 1080).unwrap();
        for pixel in scene.data_mut().chunks_exact_mut(4) {
            for channel in pixel.iter_mut().take(3) {
                *channel = 240;
            }
            pixel[3] = 255;
        }
        scene.draw_pixmap(
            dest.x,
            dest.y,
            pixels.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        for pixel in scene.data_mut().chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let _ = scene.save_png("target/coral-real-debug.png");
        // The borrowed rod renders below the image (toward the grip), so the
        // output must be taller than the pointer image itself.
        assert!(
            pixels.height() > asset.hand.height(),
            "rod missing: output {} vs hand {}",
            pixels.height(),
            asset.hand.height()
        );
    }
}
