use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Tape {
    pub samples: Vec<f32>, // mono
    pub rate: u32,
    pub pos: f64, // playback position, in samples
    pub playing: bool,
    pub mark: Option<(std::time::Instant, f64)>, // when the last output buffer began, and where
    pub paused: bool,    // recording on hold
    pub bars: Vec<f32>, // cached waveform of a finished take
}
pub type Shared = Arc<Mutex<Tape>>;

fn input<T: SizedSample>(d: &cpal::Device, c: &StreamConfig, t: Shared) -> Result<Stream, cpal::BuildStreamError>
where f32: FromSample<T> {
    let ch = c.channels as usize;
    d.build_input_stream(c, move |data: &[T], _: &_| {
        let mut t = t.lock().unwrap();
        if t.paused { return; }
        for f in data.chunks(ch) {
            let sum: f32 = f.iter().map(|&s| f32::from_sample(s)).sum();
            t.samples.push(sum / ch as f32);
        }
    }, |e| eprintln!("input: {e}"), None)
}

fn output<T: SizedSample + FromSample<f32>>(d: &cpal::Device, c: &StreamConfig, t: Shared) -> Result<Stream, cpal::BuildStreamError> {
    let (ch, out_rate) = (c.channels as usize, c.sample_rate.0 as f64);
    d.build_output_stream(c, move |data: &mut [T], _: &_| {
        let mut t = t.lock().unwrap();
        t.mark = t.playing.then(|| (std::time::Instant::now(), t.pos));
        for f in data.chunks_mut(ch) {
            let mut v = 0.0;
            if t.playing {
                let i = t.pos as usize;
                if i < t.samples.len() {
                    let a = t.samples[i];
                    let b = *t.samples.get(i + 1).unwrap_or(&a);
                    v = a + (b - a) * t.pos.fract() as f32;
                    t.pos += t.rate as f64 / out_rate;
                } else {
                    t.playing = false;
                    t.pos = t.samples.len() as f64;
                }
            }
            f.fill(T::from_sample(v));
        }
    }, |e| eprintln!("output: {e}"), None)
}

macro_rules! by_format {
    ($f:ident, $d:expr, $s:expr, $t:expr) => {{
        let c: StreamConfig = $s.config();
        match $s.sample_format() {
            SampleFormat::F32 => $f::<f32>($d, &c, $t),
            SampleFormat::I16 => $f::<i16>($d, &c, $t),
            SampleFormat::U16 => $f::<u16>($d, &c, $t),
            SampleFormat::I32 => $f::<i32>($d, &c, $t),
            other => return Err(format!("Unsupported sample format {other}")),
        }.map_err(|e| e.to_string())
    }};
}

impl Tape {
    /// Position to draw: glides between audio buffers instead of stepping with them.
    pub fn shown_pos(&self) -> f64 {
        match self.mark {
            Some((at, from)) if self.playing => (from + at.elapsed().as_secs_f64() * self.rate as f64).min(self.pos),
            _ => self.pos,
        }
    }
}

pub fn record(tape: Shared) -> Result<Stream, String> {
    let d = cpal::default_host().default_input_device().ok_or("No microphone found")?;
    let s = d.default_input_config().map_err(|e| e.to_string())?;
    *tape.lock().unwrap() = Tape { rate: s.sample_rate().0, ..Default::default() };
    let stream = by_format!(input, &d, s, tape)?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

pub fn speaker(tape: Shared) -> Result<Stream, String> {
    let d = cpal::default_host().default_output_device().ok_or("No speaker found")?;
    let s = d.default_output_config().map_err(|e| e.to_string())?;
    let stream = by_format!(output, &d, s, tape)?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

pub fn default_input_name() -> Option<String> {
    cpal::default_host().default_input_device().and_then(|d| d.name().ok())
}
