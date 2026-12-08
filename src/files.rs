use crate::audio::Tape;
use std::path::Path;

pub fn write_wav(path: &Path, samples: &[f32], rate: u32) -> Result<(), hound::Error> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec)?;
    for s in samples { w.write_sample((s.clamp(-1., 1.) * 32767.) as i16)?; }
    w.finalize()
}

pub fn read_wav(path: &Path) -> Result<Tape, hound::Error> {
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
