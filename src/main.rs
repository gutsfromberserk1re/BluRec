#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod audio;
mod menu;
use audio::{Shared, Tape};
use std::sync::Arc;
use wgpui::*;

// All coordinates are in the pixels of the 2072x759 mockup.
const W: f32 = 2072.;
const H: f32 = 759.;
const BARS: usize = 47;
const REC: (f32, f32) = (1791., 251.);
const PLAY: (f32, f32) = (1648., 251.);

/// Wallpaper, frosted panel and waveform well, rendered once (RGBA).
fn backdrop() -> Arc<RenderImage> {
    let smooth = |a: f32, b: f32, x: f32| { let t = ((x - a) / (b - a)).clamp(0., 1.); t * t * (3. - 2. * t) };
    // signed distance to a rounded rectangle
    let sdf = |x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32| {
        let qx = (x - (l + r) / 2.).abs() - (r - l) / 2. + rad;
        let qy = (y - (t + b) / 2.).abs() - (b - t) / 2. + rad;
        qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - rad
    };
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    let img = image::RgbaImage::from_fn(W as u32, H as u32, |px, py| {
        let (x, y) = (px as f32, py as f32);
        let panel = sdf(x, y, 182., 165., 1892., 555., 66.);
        let soft = if panel < 0. { 90. } else { 40. }; // extra blur under the glass
        let mut c = mix([196., 208., 242.], [160., 180., 222.], smooth(0., 1300., x));
        c = mix(c, [140., 162., 212.], smooth(450., 759., y) * (1. - smooth(900., 1900., x)));
        c = mix(c, [205., 211., 238.], smooth(1300., 2072., x) * smooth(450., 759., y));
        // diagonal light streaks
        for (offset, width, color, alpha) in [(755., 100., [226., 234., 253.], 0.9), (1180., 190., [174., 193., 240.], 0.8), (250., 70., [222., 230., 252.], 0.7)] {
            let d = (y + x * 0.37 - offset).abs();
            c = mix(c, color, alpha * (1. - smooth(width - soft, width + soft, d)));
        }
        let shadow = sdf(x, y - 22., 182., 165., 1892., 555., 66.);
        if panel > 0. { c = mix(c, [80., 96., 140.], 0.18 * (1. - smooth(-20., 55., shadow))); }
        let inside = 1. - smooth(-1., 1., panel);
        c = mix(c, [230., 236., 252.], 0.30 * inside);
        let rim = (1. - smooth(0., 7., panel.abs())) * (0.45 + 0.5 * (x / W - y / H).abs());
        c = mix(c, [255.; 3], rim);
        let well = sdf(x, y, 221., 328., 1853., 513., 44.);
        c = mix(c, [86., 94., 112.], 0.78 * (1. - smooth(-1., 1., well)));
        let n = ((px.wrapping_mul(73856093) ^ py.wrapping_mul(19349663)) % 5) as f32 - 2.; // grain
        let [r, g, b] = c.map(|v| (v + n).clamp(0., 255.) as u8);
        image::Rgba([r, g, b, 255])
    });
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(img)]))
}

fn peak(s: &[f32]) -> f32 {
    s.iter().fold(0., |m, v| m.max(v.abs()))
}

struct Recorder {
    tape: Shared,
    mic: Option<cpal::Stream>,
    out: Option<cpal::Stream>,
    bg: Arc<RenderImage>,
    focus: FocusHandle,
    dragging: bool,
    error: Option<String>,
    menu: menu::MenuState,
}

impl Recorder {
    fn toggle_record(&mut self) {
        self.error = None;
        if self.mic.take().is_some() { return; }
        self.out = None;
        match audio::record(self.tape.clone()) {
            Ok(s) => { self.mic = Some(s); self.menu.unsaved = true; }
            Err(e) => self.error = Some(e),
        }
    }

    fn toggle_play(&mut self) {
        if self.mic.is_some() || self.tape.lock().unwrap().samples.is_empty() { return; }
        if self.out.is_none() {
            match audio::speaker(self.tape.clone()) {
                Ok(s) => self.out = Some(s),
                Err(e) => { self.error = Some(e); return; }
            }
        }
        let mut t = self.tape.lock().unwrap();
        if !t.playing && t.pos >= t.samples.len() as f64 { t.pos = 0.; }
        t.playing = !t.playing;
    }

    fn seek(&mut self, x: f32) {
        let mut t = self.tape.lock().unwrap();
        let f = ((x - 266.) / (1544.)).clamp(0., 1.);
        t.pos = f as f64 * t.samples.len() as f64;
    }
}

/// Mockup-to-window transform: uniform scale, centred.
fn fit(window: &Window) -> (f32, f32, f32) {
    let v = window.viewport_size();
    let (w, h) = (f32::from(v.width), f32::from(v.height));
    let s = (w / W).min(h / H);
    (s, (w - W * s) / 2., (h - H * s) / 2.)
}

fn paint(window: &mut Window, bg: Arc<RenderImage>, tape: &Shared, recording: bool) {
    let (s, ox, oy) = fit(window);
    let p = |x: f32, y: f32| point(px(ox + x * s), px(oy + y * s));
    let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: p(x, y), size: size(px(w * s), px(h * s)) };
    let _ = window.paint_image(rect(0., 0., W, H), Corners::default(), bg, 0, false);

    let t: std::sync::MutexGuard<Tape> = tape.lock().unwrap();
    let len = t.samples.len();
    let recorded = !recording && len > 0;
    let progress = if recorded { (t.pos / len as f64) as f32 } else { 0. };
    let step = (t.rate as usize / 16).max(1); // one live bar per 1/16 s
    for i in 0..BARS {
        let level = if recorded {
            peak(&t.samples[i * len / BARS..(i + 1) * len / BARS])
        } else if recording {
            // newest at the right, scrolling left
            let end = (len / step) as isize - (BARS - 1 - i) as isize;
            if end > 0 { peak(&t.samples[(end as usize - 1) * step..end as usize * step]) } else { 0. }
        } else { 0. };
        let h = 14. + (level * 3.).min(1.).sqrt() * 148.;
        let x = 266. + i as f32 * 1544. / BARS as f32 + 7.;
        let alpha = if h < 20. { 0.3 } else if recorded && (i as f32 / BARS as f32) > progress { 0.55 } else { 0.95 };
        window.paint_quad(fill(rect(x, 420. - h / 2., 18., h), white().opacity(alpha)).corner_radii(px(9. * s)));
    }
    if recorded {
        let x = 266. + progress * 1544.;
        for (w, a) in [(46., 0.08), (30., 0.14), (16., 1.0)] {
            let extra = (w - 16.) / 2.;
            window.paint_quad(fill(rect(x - w / 2., 332. - extra, w, 176. + 2. * extra), Hsla::from(rgb(0xe8364a)).opacity(a)).corner_radii(px(w / 2. * s)));
        }
    }
    drop(t);

    // sparkle
    for (r, color) in [(46., rgb(0x7592f5)), (14., rgb(0xcbd7f6))] {
        let (cx, cy, k) = (266., 241., r * 0.16);
        let mut b = PathBuilder::fill();
        b.move_to(p(cx, cy - r));
        b.curve_to(p(cx + r, cy), p(cx + k, cy - k));
        b.curve_to(p(cx, cy + r), p(cx + k, cy + k));
        b.curve_to(p(cx - r, cy), p(cx - k, cy + k));
        b.curve_to(p(cx, cy - r), p(cx - k, cy - k));
        if let Ok(path) = b.build() { window.paint_path(path, color); }
    }

    // round glass buttons
    for ((x, y), enabled) in [(REC, true), (PLAY, recorded)] {
        if enabled {
            window.paint_quad(quad(rect(x - 59., y - 59., 118., 118.), px(59. * s), white().opacity(0.18), px(3. * s), white().opacity(0.8), BorderStyle::Solid));
        }
    }
    let dark = rgb(0x333a4d);
    if recording {
        window.paint_quad(fill(rect(REC.0 - 24., REC.1 - 24., 48., 48.), rgb(0xe8364a)).corner_radii(px(6. * s)));
    } else {
        // outlined microphone
        let (x, y) = REC;
        window.paint_quad(quad(rect(x - 14., y - 38., 28., 52.), px(14. * s), transparent_black(), px(7. * s), dark, BorderStyle::Solid));
        let mut b = PathBuilder::stroke(px(7. * s));
        b.move_to(p(x - 27., y));
        b.cubic_bezier_to(p(x + 27., y), p(x - 27., y + 35.), p(x + 27., y + 35.));
        b.move_to(p(x, y + 26.));
        b.line_to(p(x, y + 40.));
        if let Ok(path) = b.build() { window.paint_path(path, dark); }
    }
    if recorded {
        let (x, y) = PLAY;
        if tape.lock().unwrap().playing {
            for dx in [-18., 6.] { window.paint_quad(fill(rect(x + dx, y - 24., 12., 48.), dark).corner_radii(px(3. * s))); }
        } else {
            let mut b = PathBuilder::fill();
            b.move_to(p(x - 15., y - 26.));
            b.line_to(p(x + 27., y));
            b.line_to(p(x - 15., y + 26.));
            b.close();
            if let Ok(path) = b.build() { window.paint_path(path, dark); }
        }
    }
}

impl Render for Recorder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (s, ox, oy) = fit(window);
        let recording = self.mic.is_some();
        let secs = {
            let t = self.tape.lock().unwrap();
            let n = if recording || (!t.playing && t.pos == 0.) { t.samples.len() as f64 } else { t.pos };
            (n / t.rate.max(1) as f64) as u64
        };
        let time = format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
        let (bg, tape) = (self.bg.clone(), self.tape.clone());

        div().size_full().relative().bg(rgb(0xb4c4ea))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.is_held || this.menu.busy { return; }
                if e.keystroke.key == "escape" {
                    this.menu.open = false;
                    this.menu.confirm = None;
                    cx.notify();
                }
                if this.menu.confirm.is_some() { return; }
                match e.keystroke.key.as_str() {
                    "space" => this.toggle_record(),
                    "enter" => this.toggle_play(),
                    _ => return,
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                let (s, ox, oy) = fit(window);
                let (x, y) = ((f32::from(e.position.x) - ox) / s, (f32::from(e.position.y) - oy) / s);
                let hit = |c: (f32, f32)| (x - c.0).hypot(y - c.1) <= 62.;
                if this.menu.busy || this.menu.confirm.is_some() { return; }
                if hit((266., 241.)) {
                    this.menu.open = !this.menu.open;
                    cx.notify();
                    return;
                }
                if std::mem::take(&mut this.menu.open) { cx.notify(); return; }
                if hit(REC) {
                    this.toggle_record();
                } else if hit(PLAY) {
                    this.toggle_play();
                } else if this.mic.is_none() && (221. ..1853.).contains(&x) && (328. ..513.).contains(&y) {
                    this.dragging = true;
                    this.seek(x);
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if !this.dragging { return; }
                if e.pressed_button != Some(MouseButton::Left) { this.dragging = false; return; }
                let (s, ox, _) = fit(window);
                this.seek((f32::from(e.position.x) - ox) / s);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.dragging = false))
            .child(canvas(|_, _, _| {}, move |_, _, window, _| paint(window, bg, &tape, recording)).size_full())
            .child(div().absolute().left(px(ox)).top(px(oy + 215. * s)).w(px(W * s))
                .flex().justify_center()
                .text_size(px(if self.error.is_some() { 30. } else { 58. } * s))
                .text_color(rgb(0x333a4d))
                .child(self.error.clone().unwrap_or(time)))
            .children(self.overlay(s, ox, oy, cx))
    }
}

fn main() {
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(W / 2.), px(H / 2.)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| {
                // redraw about 30 times a second while recording or playing
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(33)).await;
                    let alive = this.update(cx, |r: &mut Recorder, cx| {
                        if r.mic.is_some() || r.out.is_some() { cx.notify(); }
                    });
                    if alive.is_err() { break; }
                }).detach();
                Recorder {
                    tape: Default::default(), mic: None, out: None, bg: backdrop(),
                    focus: cx.focus_handle(), dragging: false, error: None, menu: Default::default(),
                }
            });
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            // the title-bar close button asks too
            let weak = view.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |r, cx| {
                    if r.menu.busy { return false; }
                    if r.mic.is_none() && !r.needs_save() { return true; }
                    r.request(menu::Action::Quit, cx);
                    false
                }).unwrap_or(true)
            });
            view
        }).expect("failed to open window");
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.activate(true);
    });
}
