//! Logo menu, save/open, and the "save first?" dialog.
use crate::{Recorder, audio::Tape};
use std::path::Path;
use wgpui::*;

#[derive(Clone, Copy)]
pub enum Action { Quit, Open }

#[derive(Default)]
pub struct MenuState {
    pub open: bool,
    pub confirm: Option<Action>,
    pub busy: bool, // a file dialog is showing
    pub unsaved: bool,
}

fn write_wav(path: &Path, samples: &[f32], rate: u32) -> Result<(), hound::Error> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    for s in samples { w.write_sample((s.clamp(-1., 1.) * 32767.) as i16)?; }
    w.finalize()
}

fn read_wav(path: &Path) -> Result<Tape, hound::Error> {
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let max = (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 / max)).collect::<Result<_, _>>()?
        }
    };
    let ch = spec.channels.max(1) as usize;
    let samples = all.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    Ok(Tape { samples, rate: spec.sample_rate, ..Default::default() })
}

impl Recorder {
    pub fn needs_save(&self) -> bool {
        self.menu.unsaved && !self.tape.lock().unwrap().samples.is_empty()
    }

    /// Quit or open, asking first if the recording would be lost.
    pub fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        self.menu.open = false;
        if self.menu.busy { return; }
        self.mic = None; // stop recording
        self.out = None;
        self.tape.lock().unwrap().playing = false;
        if self.needs_save() { self.menu.confirm = Some(action); } else { self.run(action, cx); }
        cx.notify();
    }

    fn run(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Quit => cx.quit(),
            Action::Open => self.open(cx),
        }
    }

    pub fn save(&mut self, then: Option<Action>, cx: &mut Context<Self>) {
        self.menu.open = false;
        self.menu.confirm = None;
        self.mic = None;
        let (samples, rate) = { let t = self.tape.lock().unwrap(); (t.samples.clone(), t.rate) };
        if self.menu.busy || samples.is_empty() { return; }
        self.menu.busy = true;
        let dir = std::env::current_dir().unwrap_or_default();
        let picked = cx.prompt_for_new_path(&dir, Some("recording.wav"));
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| {
                this.menu.busy = false;
                match picked {
                    Ok(Ok(Some(mut path))) => {
                        if path.extension().is_none() { path.set_extension("wav"); }
                        match write_wav(&path, &samples, rate) {
                            Ok(()) => {
                                this.menu.unsaved = false;
                                this.error = None;
                                if let Some(a) = then { this.run(a, cx); }
                            }
                            Err(e) => this.error = Some(format!("Couldn't save: {e}")),
                        }
                    }
                    Ok(Ok(None)) => {} // cancelled: keep the recording, don't quit
                    _ => this.error = Some("Couldn't show the save dialog".into()),
                }
                cx.notify();
            });
        }).detach();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.menu.busy = true;
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| {
                this.menu.busy = false;
                match picked {
                    Ok(Ok(Some(paths))) => match paths.first().map(|p| read_wav(p)) {
                        Some(Ok(tape)) => {
                            this.out = None;
                            *this.tape.lock().unwrap() = tape;
                            this.menu.unsaved = false;
                            this.error = None;
                        }
                        Some(Err(e)) => this.error = Some(format!("Couldn't open: {e}")),
                        None => {}
                    },
                    Ok(Ok(None)) => {}
                    _ => this.error = Some("Couldn't show the open dialog".into()),
                }
                cx.notify();
            });
        }).detach();
    }

    /// The dropdown or the dialog, in darker acrylic. `s`, `ox`, `oy` map mockup pixels.
    pub fn overlay(&self, s: f32, ox: f32, oy: f32, cx: &mut Context<Self>) -> Option<Div> {
        let u = move |v: f32| px(v * s);
        let glass = move |x: f32, y: f32, w: f32| {
            div().absolute().left(px(ox + x * s)).top(px(oy + y * s)).w(u(w))
                .p(u(14.)).rounded(u(36.)).border_1().border_color(white().opacity(0.35))
                .bg(linear_gradient(160., linear_color_stop(rgba(0x4a5370ee), 0.), linear_color_stop(rgba(0x272d42f2), 1.)))
                .shadow_lg().text_color(white()).text_size(u(34.)).occlude()
        };
        let item = move |label: &'static str, cx: &mut Context<Self>, f: fn(&mut Self, &mut Context<Self>)| {
            div().id(label).px(u(26.)).py(u(12.)).rounded(u(24.)).cursor_pointer()
                .hover(|d| d.bg(white().opacity(0.16)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| { f(this, cx); cx.notify(); }))
        };
        // keep clicks on the glass from reaching the window underneath
        let block = |d: Div| d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        if let Some(action) = self.menu.confirm {
            let title = match action { Action::Quit => "Save before quitting?", Action::Open => "Save before opening another?" };
            let discard: fn(&mut Self, &mut Context<Self>) = match action {
                Action::Quit => |t, cx| { t.menu.confirm = None; t.run(Action::Quit, cx) },
                Action::Open => |t, cx| { t.menu.confirm = None; t.run(Action::Open, cx) },
            };
            let save: fn(&mut Self, &mut Context<Self>) = match action {
                Action::Quit => |t, cx| t.save(Some(Action::Quit), cx),
                Action::Open => |t, cx| t.save(Some(Action::Open), cx),
            };
            return Some(block(glass(616., 230., 840.))
                .child(div().flex().justify_center().py(u(24.)).text_size(u(40.)).child(title))
                .child(div().flex().justify_center().gap(u(24.)).pb(u(10.))
                    .child(item("Save", cx, save).bg(white().opacity(0.22)))
                    .child(item("Don't save", cx, discard))
                    .child(item("Cancel", cx, |t, _| t.menu.confirm = None))));
        }
        self.menu.open.then(|| {
            block(glass(330., 185., 270.))
                .child(item("Save", cx, |t, cx| t.save(None, cx)))
                .child(item("Open", cx, |t, cx| t.request(Action::Open, cx)))
                .child(item("Close", cx, |t, cx| t.request(Action::Quit, cx)))
        })
    }
}
