#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod audio;
mod files;
use audio::Shared;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, ViewportCommand, pos2, vec2};

const BARS: usize = 47;
const RED: Color32 = Color32::from_rgb(232, 54, 74);
/// How milky the frosted glass is (0 = clear blur, 255 = solid).
const GLASS: u8 = 95;
const DARK: Color32 = Color32::from_rgb(51, 58, 77);

#[derive(Clone, Copy, PartialEq)]
enum Action { Quit, Open }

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
    level: f32,        // smoothed mic loudness 0..1 (live waveform)
    live: Vec<f32>,    // smoothed height of each live bar 0..1
}

fn white(a: u8) -> Color32 { Color32::from_white_alpha(a) }
fn peak(s: &[f32]) -> f32 { s.iter().fold(0., |m, v| m.max(v.abs())) }

impl Recorder {
    fn toggle_record(&mut self) {
        self.error = None;
        if self.mic.take().is_some() {
            if peak(&self.tape.lock().unwrap().samples) < 0.0005 {
                self.error = Some("No sound from the mic. Check your input device".into());
            }
            return;
        }
        self.out = None;
        match audio::record(self.tape.clone()) {
            Ok(s) => { self.mic = Some(s); self.unsaved = true; }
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
        } else if let Some(path) = rfd::FileDialog::new().add_filter("WAV audio", &["wav"]).pick_file() {
            match files::read_wav(&path) {
                Ok(tape) => {
                    self.out = None;
                    *self.tape.lock().unwrap() = tape;
                    self.unsaved = false;
                    self.error = None;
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
            Ok(()) => { self.unsaved = false; self.error = None; true }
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
            if pressed(Key::Enter) { self.toggle_play(); }
        }

        // Layout is written in mockup pixels; the panel is 1710 wide.
        let area = ui.max_rect();
        let s = area.width() / 1710.;
        let p = |x: f32, y: f32| area.min + vec2(x - 182., y - 165.) * s;
        let r = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(p(x, y), vec2(w, h) * s);
        let paint = ui.painter().clone();
        let modal = self.menu || self.confirm.is_some();
        let hit = |ui: &mut egui::Ui, id: &str, rect: Rect| ui.interact(rect, egui::Id::unique(id), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);

        // glass: thin tint over the OS blur, solid if there is no blur
        let tint = if self.glass { Color32::from_rgba_unmultiplied(238, 243, 255, GLASS) } else { Color32::from_rgb(182, 197, 236) };
        paint.rect_filled(area, 8., tint);
        paint.rect_stroke(area, 8., Stroke::new(1.5, white(150)), StrokeKind::Inside);
        let back = ui.interact(area, egui::Id::unique("back"), Sense::click_and_drag());
        if back.drag_started() { ctx.send_viewport_cmd(ViewportCommand::StartDrag); }
        if back.clicked() { self.menu = false; }

        // waveform and scrubbing
        let well = r(221., 328., 1632., 185.);
        paint.rect_filled(well, 44. * s, Color32::from_rgba_unmultiplied(60, 68, 90, 170));
        let recording = self.mic.is_some();
        if !modal && !recording {
            let scrub = ui.interact(well, egui::Id::unique("well"), Sense::click_and_drag());
            if let Some(at) = scrub.interact_pointer_pos() {
                let f = ((at.x - p(266., 0.).x) / (1544. * s)).clamp(0., 1.);
                let mut t = self.tape.lock().unwrap();
                t.pos = f as f64 * t.samples.len() as f64;
                t.mark = None;
            }
        }
        let (time, dt) = ctx.input(|i| (i.time as f32, i.stable_dt.min(0.05)));
        let (secs, recorded, playing, paused) = {
            let mut t = self.tape.lock().unwrap();
            let len = t.samples.len();
            let recorded = !recording && len > 0;
            if recorded && t.bars.is_empty() {
                t.bars = (0..BARS).map(|i| peak(&t.samples[i * len / BARS..(i + 1) * len / BARS])).collect();
            }
            let gain = if recorded { 1. / peak(&t.bars).max(0.03) } else { 1. };
            let shown = t.shown_pos();
            let progress = if recorded { (shown / len as f64) as f32 } else { 0. };

            // live waveform: bars stay put, they swell and wave when the mic hears something
            if recording {
                let win = (t.rate as usize / 20).max(1).min(len);
                let rms = if win == 0 || t.paused { 0. } else {
                    (t.samples[len - win..].iter().map(|v| v * v).sum::<f32>() / win as f32).sqrt()
                };
                let target = if rms < 0.002 { 0. } else { (rms * 9.).min(1.).powf(0.6) };
                let k = if target > self.level { 30. } else { 6. };
                self.level += (target - self.level) * (1. - (-dt * k).exp());
                if self.live.len() != BARS { self.live = vec![0.; BARS]; }
                for i in 0..BARS {
                    let u = i as f32 / (BARS - 1) as f32;
                    let env = 0.2 + 0.8 * (std::f32::consts::PI * u).sin().powf(0.8);
                    let wave = 0.5 + 0.25 * (time * 7. + i as f32 * 0.55).sin() + 0.25 * (time * 4.3 - i as f32 * 0.9).sin();
                    let want = self.level * env * (0.3 + 0.7 * wave);
                    self.live[i] += (want - self.live[i]) * (1. - (-dt * 18.).exp());
                }
            } else {
                self.level = 0.;
                self.live.clear();
            }

            for i in 0..BARS {
                let h = if recording {
                    14. + if self.live[i] < 0.01 { 0. } else { self.live[i] * 148. }
                } else {
                    let level = if recorded { t.bars[i] } else { 0. };
                    14. + if level < 0.0005 { 0. } else { (level * gain).min(1.).sqrt() * 148. }
                };
                let x = 273. + i as f32 * 1544. / BARS as f32;
                let a = if h < 20. { 80 } else if recorded && i as f32 / BARS as f32 > progress { 140 } else { 240 };
                paint.rect_filled(r(x, 420. - h / 2., 18., h), 9. * s, white(a));
            }
            if recorded {
                let x = 266. + progress * 1544.;
                for (w, a) in [(46., 25), (30., 45), (14., 255)] {
                    paint.rect_filled(r(x - w / 2., 340. - (w - 14.) / 2., w, 160. + w - 14.), w / 2. * s, Color32::from_rgba_unmultiplied(232, 54, 74, a));
                }
            }
            let at = if recording || (!t.playing && t.pos == 0.) { len as f64 } else { shown };
            ((at / t.rate.max(1) as f64) as u64, recorded, t.playing, t.paused)
        };

        let (text, size) = match &self.error {
            Some(e) => (e.clone(), 30.),
            None => (format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60), 58.),
        };
        paint.text(p(1037., 251.), Align2::CENTER_CENTER, text, FontId::proportional(size * s), DARK);

        // sparkle logo (menu button): a fan mesh so it can be concave and graded
        let c = pos2(266., 241.);
        let edge: Vec<Pos2> = (0..64).map(|i| {
            let a = i as f32 / 64. * std::f32::consts::TAU;
            p(c.x + 46. * a.cos().powi(3), c.y + 46. * a.sin().powi(3))
        }).collect();
        let shade = |q: Pos2| Color32::from_rgb(91, 151, 247).lerp_to_gamma(Color32::from_rgb(169, 138, 245), ((q.x - p(220., 0.).x) / (92. * s)).clamp(0., 1.));
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(p(c.x, c.y), shade(p(c.x, c.y)));
        for q in &edge { mesh.colored_vertex(*q, shade(*q)); }
        for i in 0..64 { mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 64); }
        paint.add(mesh);
        paint.add(Shape::closed_line(edge, Stroke::new(1., Color32::from_rgb(125, 145, 246))));
        let hole = (0..32).map(|i| {
            let a = i as f32 / 32. * std::f32::consts::TAU;
            p(c.x + 15. * a.cos().powi(3), c.y + 15. * a.sin().powi(3))
        }).collect::<Vec<_>>();
        let mut inner = egui::Mesh::default();
        inner.colored_vertex(p(c.x, c.y), tint.to_opaque());
        for q in &hole { inner.colored_vertex(*q, tint.to_opaque()); }
        for i in 0..32 { inner.add_triangle(0, 1 + i, 1 + (i + 1) % 32); }
        paint.add(inner);
        if self.confirm.is_none() && hit(ui, "logo", r(215., 190., 102., 102.)).clicked() { self.menu = !self.menu; }

        // play / pause: always visible
        let live = recording || recorded;
        let ink = if live { DARK } else { Color32::from_rgba_unmultiplied(51, 58, 77, 100) };
        for x in [1648., 1791.] {
            paint.circle(p(x, 251.), 59. * s, white(45), Stroke::new(1.5, white(190)));
        }
        if (recording && !paused) || playing {
            for dx in [-18., 6.] { paint.rect_filled(r(1648. + dx, 227., 12., 48.), 3. * s, ink); }
        } else {
            paint.add(Shape::convex_polygon(vec![p(1633., 225.), p(1675., 251.), p(1633., 277.)], ink, Stroke::NONE));
        }
        if !modal && hit(ui, "play", r(1589., 192., 118., 118.)).clicked() { self.toggle_play(); }

        // mic / stop
        if recording {
            paint.rect_filled(r(1767., 227., 48., 48.), 6. * s, RED);
        } else {
            let line = Stroke::new(7. * s, DARK);
            paint.rect_stroke(r(1777., 213., 28., 52.), 14. * s, line, StrokeKind::Middle);
            paint.add(egui::epaint::CubicBezierShape::from_points_stroke([p(1764., 251.), p(1764., 286.), p(1818., 286.), p(1818., 251.)], false, Color32::TRANSPARENT, line));
            paint.line_segment([p(1791., 277.), p(1791., 291.)], line);
        }
        if !modal && hit(ui, "rec", r(1732., 192., 118., 118.)).clicked() { self.toggle_record(); }

        // dark glass menu and "save first?" dialog
        let sheet = |rect: Rect| {
            paint.rect_filled(rect, 36. * s, Color32::from_rgba_unmultiplied(40, 47, 68, 242));
            paint.rect_stroke(rect, 36. * s, Stroke::new(1., white(90)), StrokeKind::Inside);
        };
        let item = |ui: &mut egui::Ui, label: &str, rect: Rect| {
            let res = hit(ui, label, rect);
            if res.hovered() { paint.rect_filled(rect, 24. * s, white(40)); }
            paint.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(34. * s), Color32::WHITE);
            res.clicked()
        };
        if let Some(action) = self.confirm {
            sheet(r(616., 205., 840., 250.));
            let title = if action == Action::Quit { "Save before quitting?" } else { "Save before opening another?" };
            paint.text(p(1036., 275.), Align2::CENTER_CENTER, title, FontId::proportional(40. * s), Color32::WHITE);
            if item(ui, "Save", r(660., 345., 230., 76.)) && self.save() { self.run(action, &ctx); }
            if item(ui, "Don't save", r(921., 345., 230., 76.)) { self.run(action, &ctx); }
            if item(ui, "Cancel", r(1182., 345., 230., 76.)) { self.confirm = None; }
        } else if self.menu {
            sheet(r(330., 185., 270., 260.));
            if item(ui, "Save", r(344., 199., 242., 74.)) { self.save(); }
            if item(ui, "Open", r(344., 278., 242., 74.)) { self.request(Action::Open, &ctx); }
            if item(ui, "Close", r(344., 357., 242., 74.)) { self.request(Action::Quit, &ctx); }
        }

        // repaint every vsync while something is moving
        if self.mic.is_some() || playing { ctx.request_repaint(); }
    }
}

/// Turns on the OS blur. False means paint an opaque panel instead.
fn blur(_cc: &eframe::CreationContext) -> bool {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        if let Ok(RawWindowHandle::Win32(h)) = _cc.window_handle().map(|h| h.as_raw()) {
            let round: i32 = 2; // DWMWCP_ROUND, attribute 33 = corner preference
            unsafe { DwmSetWindowAttribute(h.hwnd.get() as _, 33, (&round as *const i32).cast(), 4); }
        }
        return window_vibrancy::apply_blur(_cc, None).is_ok(); // plain frosted blur, no acrylic tint/noise
    }
    #[cfg(target_os = "macos")]
    return window_vibrancy::apply_vibrancy(_cc, window_vibrancy::NSVisualEffectMaterial::Popover, None, Some(8.)).is_ok();
    #[allow(unreachable_code)]
    false
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_title("Voice Recorder")
            .with_inner_size([855., 195.])
            .with_resizable(false)
            .with_decorations(false)
            .with_transparent(true),
        ..Default::default()
    };
    eframe::run_native("Voice Recorder", options, Box::new(|cc| Ok(Box::new(Recorder { glass: blur(cc), ..Default::default() }))))
}
