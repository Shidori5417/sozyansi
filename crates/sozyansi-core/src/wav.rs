//! WAV okuma ve bellek içi 16 kHz mono WAV kodlama yardımcıları.

use std::io::Cursor;
use std::path::Path;

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

use crate::{CoreError, TARGET_SAMPLE_RATE};

/// Okunan WAV dosyasının temel ses özellikleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

/// Diskteki bir WAV dosyasını interleaved `f32` (`[-1.0, 1.0]`) olarak okur.
pub fn read_wav_f32(path: &Path) -> Result<(Vec<f32>, WavInfo), CoreError> {
    let mut reader = WavReader::open(path)?;
    let spec = reader.spec();
    let info = WavInfo {
        sample_rate: spec.sample_rate,
        channels: spec.channels,
        bits_per_sample: spec.bits_per_sample,
    };

    let samples: Vec<f32> = match spec.sample_format {
        SampleFormat::Float => reader.samples::<f32>().collect::<Result<Vec<f32>, _>>()?,
        SampleFormat::Int => {
            let bits = spec.bits_per_sample.clamp(1, 32);
            let scale = ((1i64 << (bits - 1)) as f32).max(1.0);
            reader
                .samples::<i32>()
                .map(|res| res.map(|v| (v as f32 / scale).clamp(-1.0, 1.0)))
                .collect::<Result<Vec<f32>, _>>()?
        }
    };

    Ok((samples, info))
}

/// 16 kHz mono `f32` örneklerini bellek içi 16-bit PCM WAV baytlarına kodlar.
pub fn encode_wav_16k_mono_i16(samples: &[f32]) -> Result<Vec<u8>, CoreError> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::with_capacity(samples.len() * 2 + 44));
    {
        let mut writer = WavWriter::new(&mut cursor, spec)?;
        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            let i16_val = (clamped * i16::MAX as f32).round() as i16;
            writer.write_sample(i16_val)?;
        }
        writer.finalize()?;
    }
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_in_memory_and_disk_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.wav");
        let input = vec![0.0f32, 0.5, -0.5, 0.25];
        let encoded = encode_wav_16k_mono_i16(&input).unwrap();
        std::fs::write(&path, encoded).unwrap();

        let (decoded, info) = read_wav_f32(&path).unwrap();
        assert_eq!(info.sample_rate, TARGET_SAMPLE_RATE);
        assert_eq!(info.channels, 1);
        assert_eq!(decoded.len(), input.len());
        for (a, b) in input.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 0.001);
        }
    }
}
