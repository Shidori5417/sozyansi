//! Akışlı (streaming) PCM yeniden örnekleyici (ör. 48 kHz stereo -> 16 kHz mono).

use std::f64::consts::PI;

use crate::{CoreError, TARGET_SAMPLE_RATE};

const HALF_TAPS: usize = 8;

/// Herhangi bir örnekleme hızı ve kanal sayısındaki interleaved `f32` PCM verisini
/// Whisper için gereken 16 kHz mono `f32` biçimine dönüştürür.
#[derive(Debug, Clone)]
pub struct Resampler {
    src_rate: u32,
    dst_rate: u32,
    src_channels: usize,
    step: f64,
    cutoff: f64,
    pos: f64,
    mono_buf: Vec<f32>,
}

impl Resampler {
    /// Hedef 16 kHz mono çıkışlı yeni bir yeniden örnekleyici oluşturur.
    pub fn new(src_rate: u32, src_channels: usize) -> Result<Self, CoreError> {
        Self::with_target_rate(src_rate, src_channels, TARGET_SAMPLE_RATE)
    }

    /// Özel hedef örnekleme hızıyla yeniden örnekleyici oluşturur.
    pub fn with_target_rate(
        src_rate: u32,
        src_channels: usize,
        dst_rate: u32,
    ) -> Result<Self, CoreError> {
        if src_rate == 0 || dst_rate == 0 {
            return Err(CoreError::InvalidAudioFormat(
                "Örnekleme hızı 0 olamaz".into(),
            ));
        }
        if src_channels == 0 {
            return Err(CoreError::InvalidAudioFormat(
                "Kanal sayısı 0 olamaz".into(),
            ));
        }
        let step = src_rate as f64 / dst_rate as f64;
        let cutoff = (dst_rate as f64 / src_rate as f64).min(1.0);
        let mut mono_buf = Vec::with_capacity(4096);
        if src_rate != dst_rate {
            mono_buf.resize(HALF_TAPS, 0.0);
        }
        Ok(Self {
            src_rate,
            dst_rate,
            src_channels,
            step,
            cutoff,
            pos: HALF_TAPS as f64,
            mono_buf,
        })
    }

    pub fn src_rate(&self) -> u32 {
        self.src_rate
    }

    pub fn dst_rate(&self) -> u32 {
        self.dst_rate
    }

    pub fn src_channels(&self) -> usize {
        self.src_channels
    }

    /// Yeniden örnekleyiciyi başlangıç durumuna sıfırlar.
    pub fn reset(&mut self) {
        self.mono_buf.clear();
        if self.src_rate != self.dst_rate {
            self.mono_buf.resize(HALF_TAPS, 0.0);
        }
        self.pos = HALF_TAPS as f64;
    }

    /// Interleaved giriş karelerini işler ve üretilen 16 kHz mono örnekleri döndürür.
    pub fn process(&mut self, interleaved: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        self.process_into(interleaved, &mut out);
        out
    }

    /// Interleaved giriş karelerini işler ve çıktıyı `out` vektörüne ekler.
    pub fn process_into(&mut self, interleaved: &[f32], out: &mut Vec<f32>) {
        if interleaved.is_empty() {
            return;
        }
        let ch = self.src_channels;
        let frames = interleaved.len() / ch;
        if frames == 0 {
            return;
        }

        if self.src_rate == self.dst_rate {
            out.reserve(frames);
            if ch == 1 {
                out.extend_from_slice(&interleaved[..frames]);
            } else {
                let inv = 1.0 / ch as f32;
                for frame in interleaved[..frames * ch].chunks_exact(ch) {
                    let sum: f32 = frame.iter().copied().sum();
                    out.push(sum * inv);
                }
            }
            return;
        }

        self.mono_buf.reserve(frames);
        if ch == 1 {
            self.mono_buf.extend_from_slice(&interleaved[..frames]);
        } else {
            let inv = 1.0 / ch as f32;
            for frame in interleaved[..frames * ch].chunks_exact(ch) {
                let sum: f32 = frame.iter().copied().sum();
                self.mono_buf.push(sum * inv);
            }
        }

        self.drain_sinc(out);
    }

    /// Akış sonunda tamponda bekleyen son örnekleri boşaltır.
    pub fn flush(&mut self) -> Vec<f32> {
        let mut out = Vec::new();
        if self.src_rate == self.dst_rate {
            return out;
        }
        let has_audio = self.mono_buf.len() > HALF_TAPS;
        if has_audio {
            self.mono_buf.resize(self.mono_buf.len() + HALF_TAPS, 0.0);
            self.drain_sinc(&mut out);
        }
        self.reset();
        out
    }

    fn drain_sinc(&mut self, out: &mut Vec<f32>) {
        let limit = self.mono_buf.len() as f64;
        let half = HALF_TAPS as f64;
        while self.pos + half < limit {
            let center = self.pos.floor() as isize;
            let start = (center - HALF_TAPS as isize).max(0) as usize;
            let end = ((center + HALF_TAPS as isize) as usize).min(self.mono_buf.len() - 1);

            let mut acc = 0.0f64;
            let mut w_sum = 0.0f64;
            for (idx, &sample) in self.mono_buf[start..=end].iter().enumerate() {
                let k = start + idx;
                let x = self.pos - k as f64;
                if x.abs() > half {
                    continue;
                }
                let sinc = if x.abs() < 1e-9 {
                    1.0
                } else {
                    let arg = PI * self.cutoff * x;
                    arg.sin() / arg
                };
                let win = 0.5 * (1.0 + (PI * x / half).cos());
                let w = self.cutoff * sinc * win;
                acc += sample as f64 * w;
                w_sum += w;
            }
            let sample = if w_sum.abs() > 1e-12 {
                (acc / w_sum) as f32
            } else {
                0.0
            };
            out.push(sample);
            self.pos += self.step;
        }

        let drop_count = (self.pos.floor() as usize).saturating_sub(HALF_TAPS);
        if drop_count > 0 && drop_count <= self.mono_buf.len() {
            self.mono_buf.drain(..drop_count);
            self.pos -= drop_count as f64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gen_sine_stereo(rate: u32, freq_hz: f32, seconds: f32, amp: f32) -> Vec<f32> {
        let frames = (rate as f32 * seconds).round() as usize;
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / rate as f32;
            let s = amp * (2.0 * std::f32::consts::PI * freq_hz * t).sin();
            out.push(s);
            out.push(s);
        }
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum: f32 = samples.iter().map(|s| s * s).sum();
        (sum / samples.len() as f32).sqrt()
    }

    #[test]
    fn resamples_48k_stereo_to_16k_mono_exact_length() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        let input = gen_sine_stereo(48_000, 440.0, 1.0, 0.5);
        let mut out = r.process(&input);
        out.extend(r.flush());
        assert_eq!(out.len(), 16_000);
    }

    #[test]
    fn resamples_44100_stereo_to_16k_mono_expected_ratio() {
        let mut r = Resampler::new(44_100, 2).unwrap();
        let input = gen_sine_stereo(44_100, 500.0, 1.0, 0.5);
        let mut out = r.process(&input);
        out.extend(r.flush());
        let diff = (out.len() as isize - 16_000).abs();
        assert!(diff <= 2, "beklenen ~16000, gelen {}", out.len());
    }

    #[test]
    fn preserves_passband_and_attenuates_aliasing_above_nyquist() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        let pass_in = gen_sine_stereo(48_000, 1_000.0, 0.5, 0.8);
        let mut pass_out = r.process(&pass_in);
        pass_out.extend(r.flush());
        let pass_rms = rms(&pass_out[500..pass_out.len() - 500]);
        assert!(
            pass_rms > 0.50,
            "1 kHz gecis bandi sinyali korunmali, rms={pass_rms}"
        );

        let mut r2 = Resampler::new(48_000, 2).unwrap();
        let alias_in = gen_sine_stereo(48_000, 18_000.0, 0.5, 0.8);
        let mut alias_out = r2.process(&alias_in);
        alias_out.extend(r2.flush());
        let alias_rms = rms(&alias_out[500..alias_out.len() - 500]);
        assert!(
            alias_rms < 0.05,
            "18 kHz ortusme onlenmeli, rms={alias_rms}"
        );
    }

    #[test]
    fn streaming_chunks_match_single_shot() {
        let input = gen_sine_stereo(48_000, 440.0, 0.25, 0.6);

        let mut single = Resampler::new(48_000, 2).unwrap();
        let mut single_out = single.process(&input);
        single_out.extend(single.flush());

        let mut streamed = Resampler::new(48_000, 2).unwrap();
        let mut streamed_out = Vec::new();
        for chunk in input.chunks(960) {
            streamed.process_into(chunk, &mut streamed_out);
        }
        streamed_out.extend(streamed.flush());

        assert_eq!(single_out.len(), streamed_out.len());
        for (a, b) in single_out.iter().zip(streamed_out.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn rejects_zero_rate_or_channels() {
        assert!(Resampler::new(0, 2).is_err());
        assert!(Resampler::new(48_000, 0).is_err());
    }
}
