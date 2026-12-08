#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod audio;
mod files;
use audio::Shared;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontFamily, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, ViewportCommand, pos2, vec2};

// ---- look (ported 1:1 from Echo) -----------------------------------------
const APP_NAME: &str = "Echo";
const FROST: (u8, u8, u8, u8) = (0x3A, 0x40, 0x46, 0xA0); // acrylic tint + alpha (higher = more frosted)
const PITCH: f32 = 5.; // waveform bar width 3 + gap 2
const BAR_W: f32 = 3.;
const BAR_GAP: f32 = 2.;
const CLIP: f32 = 0.985;
const PEAK_BINS: usize = 1200;
const REC_RED: Color32 = Color32::from_rgb(237, 39, 50);
const PLAYHEAD: Color32 = Color32::from_rgb(240, 90, 130);

#[derive(Clone, Copy, PartialEq)]
enum Action { Quit, Open, Record }

#[derive(Default)]
struct Recorder {
    tape: Shared,
    mic: Option<cpal::Stream>,
    out: Option<cpal::Stream>,
    glass: bool, // the OS is blurring behind us
    unsaved: bool,
    quitting: bool,
    menu: bool,
    confirm: Option<Action>,
    error: Option<String>,
    file: Option<String>,
    mic_name: String,
    level: f32,     // smoothed mic loudness 0..1
    live: Vec<f32>, // smoothed height of each live bar 0..1
    glow: f32,      // red wash while recording
}

fn white(a: u8) -> Color32 { Color32::from_white_alpha(a) }
fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 { Color32::from_rgba_unmultiplied(r, g, b, a) }
fn peak(s: &[f32]) -> f32 { s.iter().fold(0., |m, v| m.max(v.abs())) }
/// Make quiet speech visible without clipping loud peaks.
fn shape(v: f32) -> f32 { (v.max(0.).powf(0.55) * 1.15).min(1.) }
fn sans(size: f32) -> FontId { FontId::new(size, FontFamily::Proportional) }
fn light(size: f32) -> FontId { FontId::new(size, FontFamily::Name("light".into())) }
fn semibold(size: f32) -> FontId { FontId::new(size, FontFamily::Name("semibold".into())) }
fn fmt_time(ms: u64) -> String {
    let t = ms / 100;
    format!("{:02}:{:02}.{}", t / 600, (t / 10) % 60, t % 10)
}

/// Rounded rectangle filled with a white vertical gradient.
fn white_panel(p: &egui::Painter, rect: Rect, rad: f32, a_top: u8, a_bot: u8) {
    let mut pts: Vec<Pos2> = Vec::new();
    let corners = [
        (rect.right() - rad, rect.top() + rad, 270.),
        (rect.right() - rad, rect.bottom() - rad, 0.),
        (rect.left() + rad, rect.bottom() - rad, 90.),
        (rect.left() + rad, rect.top() + rad, 180.),
    ];
    for (cx, cy, start) in corners {
        for k in 0..=6 {
            let a = (start + 90. * k as f32 / 6.).to_radians();
            pts.push(pos2(cx + rad * a.cos(), cy + rad * a.sin()));
        }
    }
    let colour = |y: f32| {
        let t = ((y - rect.top()) / rect.height()).clamp(0., 1.);
        white((a_top as f32 + (a_bot as f32 - a_top as f32) * t) as u8)
    };
    let mut m = egui::Mesh::default();
    m.colored_vertex(rect.center(), colour(rect.center().y));
    for q in &pts { m.colored_vertex(*q, colour(q.y)); }
    let n = pts.len() as u32;
    for i in 0..n { m.add_triangle(0, 1 + i, 1 + (i + 1) % n); }
    p.add(m);
}

fn record_button(p: &egui::Painter, c: Pos2, hover: bool, down: bool, morph: f32, pulse: f32, active: bool) {
    let s = 46.;
    let r = (s - 3.) / 2.;
    if active {
        let halo = rgba(237, 39, 50, (120. * (1. - pulse)) as u8);
        p.circle_stroke(c, r + 4. * pulse, Stroke::new(1.6, halo));
    }
    p.circle(c, r, white(if hover { 22 } else { 10 }), Stroke::new(1.6, white(if hover { 120 } else { 80 })));
    let d = s * 0.58 + (s * 0.30 - s * 0.58) * morph;
    let rad = d / 2. + (4. - d / 2.) * morph;
    let col = if down { rgba(200, 30, 40, 255) } else { rgba(237, 39, 50, if hover { 255 } else { 235 }) };
    p.rect_filled(Rect::from_center_size(c, vec2(d, d)), rad, col);
}

fn play_button(p: &egui::Painter, c: Pos2, hover: bool, enabled: bool, playing: bool) {
    let s = 40.;
    let k = if enabled { 1. } else { 0.38 };
    let hover = hover && enabled;
    p.circle(c, (s - 2.) / 2., white(if hover { 22 } else { 10 }), Stroke::new(1.4, white(((if hover { 120. } else { 80. }) * k) as u8)));
    let ink = rgba(245, 246, 247, (235. * k) as u8);
    if playing {
        let (bw, bh, gap) = (s * 0.09, s * 0.30, s * 0.09);
        p.rect_filled(Rect::from_min_size(pos2(c.x - gap / 2. - bw, c.y - bh / 2.), vec2(bw, bh)), 1.5, ink);
        p.rect_filled(Rect::from_min_size(pos2(c.x + gap / 2., c.y - bh / 2.), vec2(bw, bh)), 1.5, ink);
    } else {
        let (w, h) = (s * 0.28, s * 0.32);
        let (x0, y0) = (c.x - w / 3., c.y - h / 2.);
        p.add(Shape::convex_polygon(vec![pos2(x0, y0), pos2(x0 + w, c.y), pos2(x0, y0 + h)], ink, Stroke::NONE));
    }
}

impl Recorder {
    fn toggle_record(&mut self) {
        self.error = None;
        if self.mic.take().is_some() {
            if peak(&self.tape.lock().unwrap().samples) < 0.0005 {
                self.error = Some("No sound from the mic. Check your input device".into());
            }
            return;
        }
        // a new take would replace the unsaved one, so ask first
        if self.needs_save() {
            self.menu = false;
            self.out = None;
            self.tape.lock().unwrap().playing = false;
            self.confirm = Some(Action::Record);
            return;
        }
        self.begin_record();
    }

    fn begin_record(&mut self) {
        self.out = None;
        match audio::record(self.tape.clone()) {
            Ok(s) => { self.mic = Some(s); self.unsaved = true; self.file = None; }
            Err(e) => self.error = Some(e),
        }
    }

    fn toggle_play(&mut self) {
        let recording = self.mic.is_some();
        self.error = None;
        {
            let mut t = self.tape.lock().unwrap();
            if recording { t.paused = !t.paused; return; }
            if t.samples.is_empty() { return; }
        }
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

    fn needs_save(&self) -> bool {
        self.unsaved && !self.tape.lock().unwrap().samples.is_empty()
    }

    fn request(&mut self, action: Action, ctx: &egui::Context) {
        self.menu = false;
        self.mic = None;
        self.out = None;
        self.tape.lock().unwrap().playing = false;
        if self.needs_save() { self.confirm = Some(action); } else { self.run(action, ctx); }
    }

    fn run(&mut self, action: Action, ctx: &egui::Context) {
        self.confirm = None;
        if action == Action::Quit {
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if action == Action::Record {
            self.begin_record();
        } else if let Some(path) = rfd::FileDialog::new().add_filter("WAV audio", &["wav"]).pick_file() {
            match files::read_wav(&path) {
                Ok(tape) => {
                    self.out = None;
                    *self.tape.lock().unwrap() = tape;
                    self.unsaved = false;
                    self.error = None;
                    self.file = path.file_name().map(|n| n.to_string_lossy().into_owned());
                }
                Err(e) => self.error = Some(format!("Couldn't open: {e}")),
            }
        }
    }

    /// Returns true only if the file was written.
    fn save(&mut self) -> bool {
        self.menu = false;
        self.mic = None;
        let (samples, rate) = { let t = self.tape.lock().unwrap(); (t.samples.clone(), t.rate) };
        if samples.is_empty() { return false; }
        let Some(mut path) = rfd::FileDialog::new().add_filter("WAV audio", &["wav"]).set_file_name("recording.wav").save_file() else { return false };
        if path.extension().is_none() { path.set_extension("wav"); }
        match files::write_wav(&path, &samples, rate) {
            Ok(()) => {
                self.unsaved = false;
                self.error = None;
                self.file = path.file_name().map(|n| n.to_string_lossy().into_owned());
                true
            }
            Err(e) => { self.error = Some(format!("Couldn't save: {e}")); false }
        }
    }
}

impl eframe::App for Recorder {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] { [0.; 4] }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && (self.mic.is_some() || self.needs_save()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.request(Action::Quit, &ctx);
        }
        let pressed = |key: Key| ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, .. } if *k == key)));
        if pressed(Key::Escape) { self.menu = false; self.confirm = None; }
        if self.confirm.is_none() {
            if pressed(Key::Space) { self.toggle_record(); }
            if pressed(Key::Enter) || pressed(Key::P) { self.toggle_play(); }
            let save_combo = ctx.input(|i| i.key_pressed(Key::S) && (i.modifiers.shift || i.modifiers.command));
            if save_combo && self.mic.is_none() { self.save(); }
        }

        let (time, dt) = ctx.input(|i| (i.time as f32, i.stable_dt.min(0.05)));
        let area = ui.max_rect();
        let (w, h) = (area.width(), area.height());
        let rc = |x: f32, y: f32, ww: f32, hh: f32| Rect::from_min_size(area.min + vec2(x, y), vec2(ww, hh));
        let paint = ui.painter().clone();
        let recording = self.mic.is_some();
        let modal = self.menu || self.confirm.is_some();
        let hit = |ui: &mut egui::Ui, id: &str, rect: Rect| ui.interact(rect, egui::Id::unique(id), Sense::click());
        let quad = |x0: f32, x1: f32, y0: f32, y1: f32, c0: Color32, c1: Color32, c2: Color32, c3: Color32| {
            let mut m = egui::Mesh::default();
            m.colored_vertex(pos2(x0, y0), c0);
            m.colored_vertex(pos2(x1, y0), c1);
            m.colored_vertex(pos2(x1, y1), c2);
            m.colored_vertex(pos2(x0, y1), c3);
            m.add_triangle(0, 1, 2);
            m.add_triangle(0, 2, 3);
            paint.add(m);
        };

        let back = ui.interact(area, egui::Id::unique("back"), Sense::click());
        if back.clicked() { self.menu = false; }

        // ---- window glass: faint dark fill over the OS acrylic, sheen, border, top highlight
        let rad = 8.;
        self.glow += ((if recording { 1. } else { 0. }) - self.glow) * (1. - (-dt * 8.).exp());
        paint.rect_filled(area, rad, rgba(26, 30, 34, if self.glass { 30 } else { 232 }));
        quad(area.left(), area.right(), area.top(), area.top() + 300f32.min(h), white(30), white(30), white(4), white(4));
        if self.glow > 0.01 {
            let top = rgba(237, 39, 50, 0);
            let bot = rgba(237, 39, 50, (38. * self.glow) as u8);
            quad(area.left(), area.right(), area.top() + h * 0.2, area.bottom(), top, top, bot, bot);
        }
        paint.rect_stroke(area, rad, Stroke::new(1., white(55)), StrokeKind::Inside);
        let (hx0, hx1, hy) = (area.left() + rad, area.right() - rad, area.top() + 1.5);
        let mid_x = (hx0 + hx1) / 2.;
        quad(hx0, mid_x, hy, hy + 1., white(0), white(46), white(46), white(0));
        quad(mid_x, hx1, hy, hy + 1., white(46), white(0), white(0), white(46));

        // ---- title bar (38px)
        let has_audio = self.tape.lock().unwrap().samples.len() > 0;
        paint.rect_filled(rc(1., 1., w - 2., 37.), 0., white(10));
        paint.rect_filled(rc(0., 37., w, 1.), 0., white(26));
        let drag = ui.interact(rc(0., 0., w - 84., 38.), egui::Id::unique("drag"), Sense::click_and_drag());
        if drag.drag_started() && !modal { ctx.send_viewport_cmd(ViewportCommand::StartDrag); }

        let logo = hit(ui, "logo", rc(8., 4., 30., 30.));
        if logo.hovered() && !self.confirm.is_some() {
            paint.rect_filled(rc(8., 4., 30., 30.), 8., white(28));
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let dot_c = area.min + vec2(23., 19.);
        paint.circle(dot_c, 6.5, rgba(237, 39, 50, 255), Stroke::new(0.6, white(55)));
        if self.confirm.is_none() && logo.clicked() { self.menu = !self.menu; }

        let mut title = match &self.file {
            Some(f) => f.clone(),
            None if has_audio => "Untitled recording".to_string(),
            None => APP_NAME.to_string(),
        };
        if has_audio && self.unsaved { title.push_str("  \u{2022}"); }
        paint.text(area.min + vec2(44., 19.), Align2::LEFT_CENTER, title, semibold(13.), rgba(247, 248, 249, 235));

        let (min_r, close_r) = (rc(w - 84., 0., 42., 38.), rc(w - 42., 0., 42., 38.));
        let (min_hit, close_hit) = (hit(ui, "min", min_r), hit(ui, "close", close_r));
        if !modal && min_hit.hovered() { paint.rect_filled(min_r, 0., white(26)); }
        if !modal && close_hit.hovered() { paint.rect_filled(close_r, 0., rgba(232, 17, 35, 210)); }
        paint.text(min_r.center(), Align2::CENTER_CENTER, "\u{2014}", sans(18.), rgba(245, 246, 247, 190));
        paint.text(close_r.center(), Align2::CENTER_CENTER, "\u{00D7}", sans(18.), if !modal && close_hit.hovered() { Color32::WHITE } else { rgba(245, 246, 247, 190) });
        if !modal && min_hit.clicked() { ctx.send_viewport_cmd(ViewportCommand::Minimized(true)); }
        if !modal && close_hit.clicked() { self.request(Action::Quit, &ctx); }

        // ---- waveform rect and scrubbing
        let wf = rc(18., 108., w - 36., (h - 124.).max(60.));
        let recorded = !recording && has_audio;
        let seekable = recorded && !modal;
        let scrub = ui.interact(wf, egui::Id::unique("well"), if seekable { Sense::click_and_drag() } else { Sense::hover() });
        if seekable && scrub.hovered() { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        if seekable {
            if let Some(at) = scrub.interact_pointer_pos() {
                let (l, r) = (wf.left() + 14.5, wf.right() - 14.5);
                let f = ((at.x - l) / (r - l).max(1.)).clamp(0., 1.);
                let mut t = self.tape.lock().unwrap();
                t.pos = f as f64 * t.samples.len() as f64;
                t.mark = None;
            }
        }
        let hover_x = if seekable && !scrub.dragged() { scrub.hover_pos().map(|p| p.x) } else { None };

        let (ms, playing, paused, total_ms, at_start) = {
            let mut t = self.tape.lock().unwrap();
            let len = t.samples.len();
            if recorded && t.bars.is_empty() {
                let bins = len.min(PEAK_BINS);
                t.bars = (0..bins).map(|i| peak(&t.samples[i * len / bins..(i + 1) * len / bins])).collect();
            }
            let shown = t.shown_pos();
            let progress = if recorded { (shown / len as f64) as f32 } else { 0. };

            let r = wf.shrink(0.5);
            white_panel(&paint, r, 14., 22, 8);
            paint.rect_stroke(wf, 14., Stroke::new(1., white(30)), StrokeKind::Inside);
            let (left, right) = (r.left() + 14., r.right() - 14.);
            let mid = r.center().y;
            let half = r.height() * 0.38;
            paint.rect_filled(Rect::from_min_max(pos2(left, mid - 0.5), pos2(right, mid + 0.5)), 0., white(14));
            let n = (((right - left) / PITCH).floor() as usize).max(1);

            // live waveform: bars stay put and swell/wave when the mic hears something
            if recording {
                let win = (t.rate as usize / 20).max(1).min(len);
                let rms = if win == 0 || t.paused { 0. } else {
                    (t.samples[len - win..].iter().map(|v| v * v).sum::<f32>() / win as f32).sqrt()
                };
                let target = if rms < 0.002 { 0. } else { (rms * 9.).min(1.).powf(0.6) };
                let k = if target > self.level { 30. } else { 6. };
                self.level += (target - self.level) * (1. - (-dt * k).exp());
                if self.live.len() != n { self.live = vec![0.; n]; }
                for i in 0..n {
                    let u = i as f32 / (n - 1).max(1) as f32;
                    let env = 0.2 + 0.8 * (std::f32::consts::PI * u).sin().powf(0.8);
                    let wave = 0.5 + 0.25 * (time * 7. + i as f32 * 0.55).sin() + 0.25 * (time * 4.3 - i as f32 * 0.9).sin();
                    let want = self.level * env * (0.3 + 0.7 * wave);
                    self.live[i] += (want - self.live[i]) * (1. - (-dt * 18.).exp());
                }
            } else {
                self.level = 0.;
                self.live.clear();
            }

            // one bar: capsule with a vertical alpha gradient (edge -> centre -> edge)
            let bar = |x: f32, v: f32, kind: u8, opacity: f32| {
                let (rgb, edge, cen) = match kind {
                    1 => ((240u8, 243u8, 245u8), 60., 140.),
                    2 => ((255, 118, 150), 150., 240.),
                    _ => ((240, 243, 245), 130., 232.),
                };
                let hh = (half * v).max(2.);
                let col = |d: f32| {
                    let t = (d / half).clamp(0., 1.);
                    rgba(rgb.0, rgb.1, rgb.2, ((cen + (edge - cen) * t) * opacity) as u8)
                };
                let (y0, y1) = (mid - hh + BAR_W / 2., mid + hh - BAR_W / 2.);
                let mut m = egui::Mesh::default();
                for (y, c) in [(y0, col(hh)), (mid, col(0.)), (y1, col(hh))] {
                    m.colored_vertex(pos2(x, y), c);
                    m.colored_vertex(pos2(x + BAR_W, y), c);
                }
                m.add_triangle(0, 1, 2);
                m.add_triangle(1, 2, 3);
                m.add_triangle(2, 3, 4);
                m.add_triangle(3, 4, 5);
                paint.add(m);
                paint.circle_filled(pos2(x + BAR_W / 2., y0), BAR_W / 2., col(hh));
                paint.circle_filled(pos2(x + BAR_W / 2., y1), BAR_W / 2., col(hh));
            };

            let mut head = None;
            if recording {
                for i in 0..n {
                    let x = left + i as f32 * PITCH + 2.;
                    let v = self.live.get(i).copied().unwrap_or(0.);
                    let fade = ((x - left) / 40.).min((right - x) / 40.).clamp(0., 1.);
                    bar(x, v, 0, fade * if v > 0.02 { 1. } else { 0.45 });
                }
            } else if recorded {
                let h_x = left + (right - left) * progress;
                head = Some(h_x);
                let src = &t.bars;
                let count = src.len();
                for i in 0..n {
                    let a = i * count / n;
                    let b = ((i + 1) * count / n).max(a + 1).min(count);
                    let raw = src[a..b].iter().fold(0f32, |m, v| m.max(*v));
                    let v = shape(raw);
                    let x = left + i as f32 * PITCH + 2.;
                    let played = x + BAR_W / 2. <= h_x;
                    let kind = if raw >= CLIP { 2 } else if played { 0 } else { 1 };
                    bar(x, v, kind, if v > 0.02 { 1. } else { 0.5 });
                }
            } else {
                // nothing recorded yet: dotted baseline in front of the playhead
                let h_x = left + (right - left) * 0.62;
                head = Some(h_x);
                let mut x = h_x + PITCH;
                while x < right {
                    paint.rect_filled(Rect::from_min_size(pos2(x, mid - 1.), vec2(BAR_W, 2.)), 0., rgba(238, 241, 243, 70));
                    x += PITCH;
                }
                let n_vis = ((h_x - left) / PITCH) as i32 + 2;
                for k in 0..n_vis {
                    let x = h_x - (k + 1) as f32 * PITCH + BAR_GAP;
                    let fade = ((x - left) / 70.).clamp(0., 1.);
                    if fade > 0. && x >= left { bar(x, 0., 0, fade * 0.45); }
                }
            }

            if let Some(hx) = hover_x {
                let hx = hx.clamp(left, right);
                paint.line_segment([pos2(hx, r.top() + 10.), pos2(hx, r.bottom() - 10.)], Stroke::new(1., white(52)));
            }
            if let Some(hd) = head {
                paint.rect_filled(Rect::from_min_size(pos2(hd - 3., r.top() + 5.), vec2(6., r.height() - 10.)), 3., rgba(240, 90, 130, 40));
                paint.rect_filled(Rect::from_min_size(pos2(hd - 1., r.top() + 7.), vec2(2., r.height() - 14.)), 1., PLAYHEAD);
                paint.circle_filled(pos2(hd, r.top() + 7.), 3.5, PLAYHEAD);
            }

            let rate = t.rate.max(1) as f64;
            let at = if recording || (!t.playing && t.pos == 0.) { len as f64 } else { shown };
            ((at / rate * 1000.) as u64, t.playing, t.paused, (len as f64 / rate * 1000.) as u64, t.pos == 0.)
        };

        // grip (three faint dots) + resize
        for i in 0..3 {
            for j in 0..(3 - i) {
                paint.circle_filled(area.min + vec2(w - 6. - j as f32 * 4., h - 6. - i as f32 * 4.), 1., white(70));
            }
        }
        let grip = ui.interact(rc(w - 18., h - 18., 18., 18.), egui::Id::unique("grip"), Sense::click_and_drag());
        if grip.hovered() { ctx.set_cursor_icon(CursorIcon::ResizeNwSe); }
        if grip.drag_started() && !modal { ctx.send_viewport_cmd(ViewportCommand::BeginResize(egui::viewport::ResizeDirection::SouthEast)); }

        // ---- top row: timer, rec dot, hint, play, record (centre line y = 73)
        let cy = 73.;
        let timer = paint.text(area.min + vec2(18., cy), Align2::LEFT_CENTER, fmt_time(ms), light(26.), rgba(246, 247, 248, 240));
        if recording && (ms / 500) % 2 == 0 {
            let c = pos2(timer.right() + 12. + 6., area.min.y + cy);
            paint.circle_filled(c, 5.5, rgba(237, 39, 50, 60));
            paint.circle_filled(c, 3.5, REC_RED);
        }

        let name = if self.mic_name.is_empty() { None } else { Some(self.mic_name.clone()) };
        let (hint, warn) = if let Some(e) = &self.error {
            (e.clone(), true)
        } else if name.is_none() {
            ("No microphone found".to_string(), false)
        } else {
            let n = name.unwrap_or_default();
            let s = if recording && paused { format!("Paused  \u{00B7}  P to resume  \u{00B7}  {n}") }
                else if recording { format!("Press Space to stop  \u{00B7}  {n}") }
                else if playing { "Playing  \u{00B7}  click the waveform to seek".to_string() }
                else if recorded && !at_start { format!("Paused  \u{00B7}  {} long  \u{00B7}  P to resume", fmt_time(total_ms)) }
                else if recorded { format!("Space to record  \u{00B7}  P to play  \u{00B7}  {n}") }
                else { format!("Press Space to record  \u{00B7}  {n}") };
            (s, false)
        };
        paint.text(area.min + vec2(w - 136., cy), Align2::RIGHT_CENTER, hint, sans(12.), if warn { rgba(255, 176, 120, 235) } else { rgba(238, 241, 243, 125) });

        let live = recording || recorded;
        let pc = area.min + vec2(w - 104., cy);
        let play_hit = hit(ui, "play", Rect::from_center_size(pc, vec2(40., 40.)));
        let play_hover = !modal && live && play_hit.hovered();
        if play_hover { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        play_button(&paint, pc, play_hover, live, (recording && !paused) || playing);
        if !modal && live && play_hit.clicked() { self.toggle_play(); }

        let rcn = area.min + vec2(w - 45., cy);
        let rec_hit = hit(ui, "rec", Rect::from_center_size(rcn, vec2(54., 54.)));
        let rec_hover = !modal && rec_hit.hovered();
        if rec_hover { ctx.set_cursor_icon(CursorIcon::PointingHand); }
        let t01 = ctx.animate_bool_with_time(egui::Id::new("morph"), recording, 0.19);
        let morph = 1. - (1. - t01).powi(3);
        let pulse = (time % 1.4) / 1.4;
        record_button(&paint, rcn, rec_hover, rec_hover && rec_hit.is_pointer_button_down_on(), morph, pulse, recording);
        if !modal && rec_hit.clicked() { self.toggle_record(); }

        // ---- glass menu (Echo's dark popup)
        let item_btn = |ui: &mut egui::Ui, id: &str, rect: Rect, enabled: bool| -> bool {
            if !enabled { return false; }
            let res = ui.interact(rect, egui::Id::unique(id), Sense::click());
            if res.hovered() { paint.rect_filled(rect, 6., white(34)); }
            res.clicked()
        };
        if self.confirm.is_none() && self.menu {
            let playing_now = playing;
            let (mx, my, mw) = (9., 38., 209.);
            // rows: (label, shortcut, enabled, action id) ; None = separator
            let rows: [Option<(&str, &str, bool, u8)>; 6] = [
                Some(("Open WAV\u{2026}", "", true, 0)),
                Some(("Save", "Shift+S", has_audio && !recording, 1)),
                None,
                Some((if recording { "Stop" } else { "Record" }, "Space", true, 2)),
                Some((if playing_now { "Pause playback" } else { "Play" }, "P", has_audio && !recording, 3)),
                Some(("Quit", "", true, 4)),
            ];
            let mh: f32 = 12. + rows.iter().map(|r| if r.is_some() { 35. } else { 11. }).sum::<f32>();
            let sheet = rc(mx, my, mw, mh);
            paint.rect_filled(sheet, 10., rgba(34, 38, 42, 245));
            paint.rect_stroke(sheet, 10., Stroke::new(1., white(55)), StrokeKind::Inside);
            let mut y = my + 6.;
            let mut chosen = None;
            for row in rows {
                match row {
                    Some((label, key, enabled, id)) => {
                        let r = rc(mx + 6., y + 1., mw - 12., 33.);
                        if item_btn(ui, label, r, enabled) { chosen = Some(id); }
                        let ink = if enabled { rgba(242, 244, 245, 255) } else { rgba(242, 244, 245, 110) };
                        paint.text(pos2(r.left() + 14., r.center().y), Align2::LEFT_CENTER, label, sans(13.), ink);
                        if !key.is_empty() { paint.text(pos2(sheet.left() + 121., r.center().y), Align2::LEFT_CENTER, key, sans(13.), ink); }
                        y += 35.;
                    }
                    None => {
                        paint.rect_filled(rc(mx + 14., y + 5., mw - 28., 1.), 0., white(30));
                        y += 11.;
                    }
                }
            }
            match chosen {
                Some(0) => self.request(Action::Open, &ctx),
                Some(1) => { self.save(); }
                Some(2) => { self.menu = false; self.toggle_record(); }
                Some(3) => { self.menu = false; self.toggle_play(); }
                Some(4) => self.request(Action::Quit, &ctx),
                _ => {}
            }
        }

        // ---- "save first?" dialog (Echo's glass dialog)
        if let Some(action) = self.confirm {
            paint.rect_filled(area, rad, rgba(0, 0, 0, 80));
            let (dw, dh) = (430., 174.);
            let (dx, dy) = (((w - dw) / 2.).max(0.), ((h - dh) / 2.).max(0.));
            let sheet = rc(dx, dy, dw, dh);
            paint.rect_filled(sheet, rad, rgba(26, 30, 34, 245));
            paint.rect_filled(rc(dx + 1., dy + 1., dw - 2., 39.), egui::epaint::CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, white(10));
            paint.rect_filled(rc(dx + 1., dy + 39., dw - 2., 1.), 0., white(26));
            paint.rect_stroke(sheet, rad, Stroke::new(1., white(55)), StrokeKind::Inside);
            paint.circle(area.min + vec2(dx + 20., dy + 20.), 5.75, rgba(237, 39, 50, 255), Stroke::new(0.5, white(55)));
            paint.text(area.min + vec2(dx + 36., dy + 20.), Align2::LEFT_CENTER, APP_NAME, semibold(13.), rgba(238, 240, 241, 255));

            let cr = rc(dx + dw - 44., dy, 44., 40.);
            let ch = hit(ui, "dlg-x", cr);
            if ch.hovered() { paint.rect_filled(cr, 0., rgba(232, 17, 35, 210)); }
            paint.text(cr.center(), Align2::CENTER_CENTER, "\u{00D7}", sans(18.), if ch.hovered() { Color32::WHITE } else { rgba(245, 246, 247, 190) });
            if ch.clicked() { self.confirm = None; }

            let amber = rgba(255, 196, 61, 255);
            let gc = area.min + vec2(dx + 24. + 20., dy + 62. + 20.);
            paint.circle(gc, 18., rgba(255, 196, 61, 40), Stroke::new(1.6, amber));
            paint.text(gc, Align2::CENTER_CENTER, "!", semibold(20.), amber);
            let title = match action {
                Action::Quit => "Save before quitting?",
                Action::Open => "Save before opening another?",
                Action::Record => "Save before recording a new one?",
            };
            paint.text(area.min + vec2(dx + 80., dy + 62.), Align2::LEFT_TOP, title, semibold(14.), rgba(238, 240, 241, 255));
            paint.text(area.min + vec2(dx + 80., dy + 86.), Align2::LEFT_TOP, "Your recording hasn't been saved.", sans(13.), rgba(238, 240, 241, 170));

            let dlg_btn = |ui: &mut egui::Ui, label: &str, rect: Rect, primary: bool| -> bool {
                let res = ui.interact(rect, egui::Id::unique(label), Sense::click());
                let down = res.is_pointer_button_down_on();
                let (fill, border) = if primary {
                    (if down { rgba(200, 30, 40, 235) } else if res.hovered() { rgba(247, 59, 70, 235) } else { rgba(237, 39, 50, 215) }, white(50))
                } else {
                    (white(if down { 56 } else if res.hovered() { 38 } else { 20 }), white(34))
                };
                if res.hovered() { ui.ctx().set_cursor_icon(CursorIcon::PointingHand); }
                paint.rect_filled(rect, 8., fill);
                paint.rect_stroke(rect, 8., Stroke::new(1., border), StrokeKind::Inside);
                paint.text(rect.center(), Align2::CENTER_CENTER, label, sans(13.), rgba(244, 245, 246, 255));
                res.clicked()
            };
            let by = dy + 122.;
            let bx = dx + dw - 24. - (76. + 98. + 76. + 16.);
            if dlg_btn(ui, "Save", rc(bx, by, 76., 32.), true) && self.save() { self.run(action, &ctx); }
            if dlg_btn(ui, "Don't save", rc(bx + 84., by, 98., 32.), false) { self.run(action, &ctx); }
            if dlg_btn(ui, "Cancel", rc(bx + 190., by, 76., 32.), false) { self.confirm = None; }
        }

        if recording || playing || self.glow > 0.01 { ctx.request_repaint(); }
    }
}

/// Echo's acrylic (ACCENT_ENABLE_ACRYLICBLURBEHIND via SetWindowCompositionAttribute).
#[cfg(windows)]
fn acrylic(hwnd: *mut core::ffi::c_void) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    #[repr(C)]
    struct Accent { state: i32, flags: i32, color: u32, anim: i32 }
    #[repr(C)]
    struct Data { attr: i32, data: *mut core::ffi::c_void, size: usize }
    type SetWca = unsafe extern "system" fn(*mut core::ffi::c_void, *mut Data) -> i32;
    unsafe {
        let user32 = LoadLibraryA(b"user32.dll\0".as_ptr());
        if user32.is_null() { return false; }
        let Some(f) = GetProcAddress(user32, b"SetWindowCompositionAttribute\0".as_ptr()) else { return false };
        let f: SetWca = std::mem::transmute(f);
        let (r, g, b, a) = FROST;
        let mut acc = Accent { state: 4, flags: 2, color: (a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | r as u32, anim: 0 };
        let mut d = Data { attr: 19, data: (&mut acc as *mut Accent).cast(), size: std::mem::size_of::<Accent>() };
        f(hwnd, &mut d) != 0
    }
}

/// Turns on the OS blur. False means paint an opaque panel instead.
fn blur(_cc: &eframe::CreationContext) -> bool {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        if let Ok(RawWindowHandle::Win32(h)) = _cc.window_handle().map(|h| h.as_raw()) {
            let hwnd = h.hwnd.get() as *mut core::ffi::c_void;
            let (round, dark): (i32, i32) = (2, 1); // 33 = rounded corners (Win 11), 20 = dark mode
            unsafe {
                DwmSetWindowAttribute(hwnd as _, 33, (&round as *const i32).cast(), 4);
                DwmSetWindowAttribute(hwnd as _, 20, (&dark as *const i32).cast(), 4);
            }
            return acrylic(hwnd);
        }
        return false;
    }
    #[cfg(target_os = "macos")]
    return window_vibrancy::apply_vibrancy(_cc, window_vibrancy::NSVisualEffectMaterial::HudWindow, None, Some(8.)).is_ok();
    #[allow(unreachable_code)]
    false
}

/// Segoe UI (regular / light for the timer / semibold for titles) when it exists.
fn fonts(ctx: &egui::Context) {
    let mut fd = egui::FontDefinitions::default();
    let base = fd.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let dir = std::path::Path::new("C:\\Windows\\Fonts");
    let mut load = |file: &str, key: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => { fd.font_data.insert(key.to_string(), egui::FontData::from_owned(bytes).into()); true }
            Err(_) => false,
        }
    };
    let (reg, lig, sem) = (load("segoeui.ttf", "segoe"), load("segoeuil.ttf", "segoe-light"), load("seguisb.ttf", "segoe-semibold"));
    let with = |first: Option<&str>| -> Vec<String> {
        let mut v: Vec<String> = first.map(|k| vec![k.to_string()]).unwrap_or_default();
        v.extend(base.iter().cloned());
        v
    };
    fd.families.insert(FontFamily::Proportional, with(if reg { Some("segoe") } else { None }));
    fd.families.insert(FontFamily::Name("light".into()), with(if lig { Some("segoe-light") } else if reg { Some("segoe") } else { None }));
    fd.families.insert(FontFamily::Name("semibold".into()), with(if sem { Some("segoe-semibold") } else if reg { Some("segoe") } else { None }));
    ctx.set_fonts(fd);
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([760., 240.])
            .with_min_inner_size([520., 212.])
            .with_resizable(true)
            .with_decorations(false)
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(|cc| {
        fonts(&cc.egui_ctx);
        Ok(Box::new(Recorder { glass: blur(cc), mic_name: audio::default_input_name().unwrap_or_default(), ..Default::default() }))
    }))
}
