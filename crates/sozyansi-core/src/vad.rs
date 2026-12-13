//! Konuşma etkinliği algılama (VAD) ve dilimleme motoru.
//!
//! Varsayılan olarak enerji (dBFS) tabanlı [`EnergyVad`] kullanılır. İsteğe bağlı
//! Silero VAD (ONNX vb.) uygulamaları [`VadEngine`] trait'i üzerinden takılabilir.

use std::collections::VecDeque;

use crate::TARGET_SAMPLE_RATE;

/// 16 kHz'de 30 ms çerçeve boyutu (480 örnek).
pub const DEFAULT_FRAME_SAMPLES: usize = 480;

/// Tek bir ses çerçevesi için VAD kararı.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadDecision {
    pub is_speech: bool,
    /// 0.0..=1.0 arası konuşma olasılığı / güven puanı.
    pub probability: f32,
    /// Çerçevenin dBFS cinsinden RMS seviyesi.
    pub rms_dbfs: f32,
}

/// Konuşma algılama motoru soyutlaması (enerji tabanlı veya Silero VAD).
pub trait VadEngine: Send {
    /// Her çağrıda beklenen 16 kHz mono örnek sayısı.
    fn frame_samples(&self) -> usize;

    /// Verilen 16 kHz mono çerçevede konuşma olup olmadığını belirler.
    fn analyze(&mut self, frame_16k_mono: &[f32]) -> VadDecision;

    /// İç durumu sıfırlar.
    fn reset(&mut self);
}

/// Enerji (RMS dBFS) tabanlı VAD yapılandırması.
#[derive(Debug, Clone, Copy)]
pub struct EnergyVadConfig {
    /// Konuşma eşiği (dBFS). Varsayılan: `-42.0`.
    pub threshold_db: f32,
    /// Çerçeve boyutu (örnek, 16 kHz'de 480 = 30 ms).
    pub frame_samples: usize,
}

impl Default for EnergyVadConfig {
    fn default() -> Self {
        Self {
            threshold_db: -42.0,
            frame_samples: DEFAULT_FRAME_SAMPLES,
        }
    }
}

/// Saf Rust enerji tabanlı VAD motoru.
#[derive(Debug, Clone)]
pub struct EnergyVad {
    cfg: EnergyVadConfig,
}

impl EnergyVad {
    pub fn new(cfg: EnergyVadConfig) -> Self {
        Self { cfg }
    }

    pub fn threshold_db(&self) -> f32 {
        self.cfg.threshold_db
    }
}

impl Default for EnergyVad {
    fn default() -> Self {
        Self::new(EnergyVadConfig::default())
    }
}

impl VadEngine for EnergyVad {
    fn frame_samples(&self) -> usize {
        self.cfg.frame_samples
    }

    fn analyze(&mut self, frame_16k_mono: &[f32]) -> VadDecision {
        let db = frame_rms_dbfs(frame_16k_mono);
        let is_speech = db >= self.cfg.threshold_db;
        // Eşik çevresinde yumuşak 0..1 güven eğrisi.
        let probability = ((db - (self.cfg.threshold_db - 12.0)) / 24.0).clamp(0.0, 1.0);
        VadDecision {
            is_speech,
            probability,
            rms_dbfs: db,
        }
    }

    fn reset(&mut self) {}
}

/// Silero VAD entegrasyonu için gelecekteki ONNX arka ucuna hazır adaptör sözleşmesi.
///
/// Harici bir Silero oturumu (`ort` vb.) bu trait üzerinden [`SpeechSlicer`] içine
/// takılabilir; henüz bağlı bir ONNX modeli olmadığında enerji tabanlı yedeğe düşebilir.
pub trait SileroPredictor: Send {
    fn predict_probability(&mut self, frame_16k_mono: &[f32]) -> f32;
    fn reset_states(&mut self);
}

/// Dışarıdan sağlanan bir [`SileroPredictor`] örneğini [`VadEngine`] olarak sarar.
pub struct SileroVad<P: SileroPredictor> {
    predictor: P,
    threshold: f32,
    frame_samples: usize,
}

impl<P: SileroPredictor> SileroVad<P> {
    pub fn new(predictor: P, threshold: f32) -> Self {
        Self {
            predictor,
            threshold: threshold.clamp(0.05, 0.95),
            frame_samples: 512,
        }
    }
}

impl<P: SileroPredictor> VadEngine for SileroVad<P> {
    fn frame_samples(&self) -> usize {
        self.frame_samples
    }

    fn analyze(&mut self, frame_16k_mono: &[f32]) -> VadDecision {
        let probability = self.predictor.predict_probability(frame_16k_mono);
        let rms_dbfs = frame_rms_dbfs(frame_16k_mono);
        VadDecision {
            is_speech: probability >= self.threshold,
            probability,
            rms_dbfs,
        }
    }

    fn reset(&mut self) {
        self.predictor.reset_states();
    }
}

/// Konuşma dilimleyici yapılandırması.
#[derive(Debug, Clone, Copy)]
pub struct SlicerConfig {
    pub sample_rate: u32,
    /// Konuşma başlangıcından önce eklenecek ön tampon (ms).
    pub pre_roll_ms: u64,
    /// Bir dilimin geçerli sayılması için gereken en az konuşma süresi (ms).
    pub min_speech_ms: u64,
    /// Sessizlik bu süreye ulaşınca dilim kesilir (ms).
    pub silence_hangover_ms: u64,
    /// Tek dilimin azami süresi (ms). Varsayılan ~10 saniye.
    pub max_slice_ms: u64,
}

impl Default for SlicerConfig {
    fn default() -> Self {
        Self {
            sample_rate: TARGET_SAMPLE_RATE,
            pre_roll_ms: 180,
            min_speech_ms: 240,
            silence_hangover_ms: 450,
            max_slice_ms: 10_000,
        }
    }
}

/// Transkripsiyon işçisine gönderilecek tekil konuşma dilimi (16 kHz mono).
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechChunk {
    pub id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub samples: Vec<f32>,
}

impl SpeechChunk {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// 16 kHz mono ses akışını VAD kararlarına göre ~10 sn üst sınırlı dilimlere böler.
pub struct SpeechSlicer {
    vad: Box<dyn VadEngine>,
    cfg: SlicerConfig,
    frame_samples: usize,
    pending_input: Vec<f32>,
    pre_roll: VecDeque<Vec<f32>>,
    max_pre_roll_frames: usize,
    min_speech_frames: usize,
    hangover_frames: usize,
    tail_keep_frames: usize,
    max_slice_samples: usize,

    speaking: bool,
    active_samples: Vec<f32>,
    speech_start_sample: u64,
    speech_frames: usize,
    silence_frames: usize,
    total_samples_seen: u64,
    next_chunk_id: u64,
}

impl SpeechSlicer {
    pub fn new(vad: Box<dyn VadEngine>, cfg: SlicerConfig) -> Self {
        let frame_samples = vad.frame_samples().max(1);
        let frame_ms = ((frame_samples as u64 * 1000) / cfg.sample_rate.max(1) as u64).max(1);
        let max_pre_roll_frames = (cfg.pre_roll_ms / frame_ms) as usize;
        let min_speech_frames = (cfg.min_speech_ms.div_ceil(frame_ms) as usize).max(1);
        let hangover_frames = (cfg.silence_hangover_ms.div_ceil(frame_ms) as usize).max(1);
        let tail_keep_frames = (120u64 / frame_ms) as usize;
        let max_slice_samples =
            ((cfg.max_slice_ms as usize * cfg.sample_rate as usize) / 1000).max(frame_samples);

        Self {
            vad,
            cfg,
            frame_samples,
            pending_input: Vec::with_capacity(frame_samples * 2),
            pre_roll: VecDeque::with_capacity(max_pre_roll_frames + 1),
            max_pre_roll_frames,
            min_speech_frames,
            hangover_frames,
            tail_keep_frames,
            max_slice_samples,
            speaking: false,
            active_samples: Vec::with_capacity(max_slice_samples),
            speech_start_sample: 0,
            speech_frames: 0,
            silence_frames: 0,
            total_samples_seen: 0,
            next_chunk_id: 1,
        }
    }

    /// Gelen 16 kHz mono örnekleri işler ve tamamlanan konuşma dilimlerini döndürür.
    pub fn push_samples(&mut self, samples: &[f32]) -> Vec<SpeechChunk> {
        let mut out = Vec::new();
        self.pending_input.extend_from_slice(samples);

        while self.pending_input.len() >= self.frame_samples {
            let frame: Vec<f32> = self.pending_input.drain(..self.frame_samples).collect();
            if let Some(chunk) = self.process_frame(&frame) {
                out.push(chunk);
            }
        }
        out
    }

    /// Akış sonunda yarım kalmış son çerçeveyi ve etkin konuşma tamponunu boşaltır.
    pub fn flush(&mut self) -> Option<SpeechChunk> {
        if !self.pending_input.is_empty() {
            let mut last = std::mem::take(&mut self.pending_input);
            let orig_len = last.len();
            last.resize(self.frame_samples, 0.0);
            let decision = self.vad.analyze(&last);
            if self.speaking {
                self.active_samples.extend_from_slice(&last[..orig_len]);
                if decision.is_speech {
                    self.speech_frames += 1;
                }
            } else if decision.is_speech {
                self.start_speaking_with_pre_roll(&last[..orig_len], self.total_samples_seen);
                self.speech_frames = 1;
            }
            self.total_samples_seen += orig_len as u64;
        }

        if self.speaking && self.speech_frames >= self.min_speech_frames {
            Some(self.emit_active(false))
        } else {
            self.reset_active();
            None
        }
    }

    fn process_frame(&mut self, frame: &[f32]) -> Option<SpeechChunk> {
        let decision = self.vad.analyze(frame);
        let frame_start = self.total_samples_seen;
        self.total_samples_seen += frame.len() as u64;

        if !self.speaking {
            if decision.is_speech {
                self.start_speaking_with_pre_roll(frame, frame_start);
                self.speech_frames = 1;
                self.silence_frames = 0;
                if self.active_samples.len() >= self.max_slice_samples {
                    return Some(self.emit_active(false));
                }
            } else if self.max_pre_roll_frames > 0 {
                if self.pre_roll.len() >= self.max_pre_roll_frames {
                    self.pre_roll.pop_front();
                }
                self.pre_roll.push_back(frame.to_vec());
            }
            return None;
        }

        self.active_samples.extend_from_slice(frame);
        if decision.is_speech {
            self.speech_frames += 1;
            self.silence_frames = 0;
        } else {
            self.silence_frames += 1;
        }

        if self.active_samples.len() >= self.max_slice_samples {
            return if self.speech_frames >= self.min_speech_frames {
                Some(self.emit_active(false))
            } else {
                self.reset_active();
                None
            };
        }

        if self.silence_frames >= self.hangover_frames {
            return if self.speech_frames >= self.min_speech_frames {
                Some(self.emit_active(true))
            } else {
                self.reset_active();
                None
            };
        }

        None
    }

    fn start_speaking_with_pre_roll(&mut self, frame: &[f32], frame_start: u64) {
        self.speaking = true;
        self.active_samples.clear();
        let mut pre_len = 0u64;
        for pre in self.pre_roll.drain(..) {
            pre_len += pre.len() as u64;
            self.active_samples.extend_from_slice(&pre);
        }
        self.speech_start_sample = frame_start.saturating_sub(pre_len);
        self.active_samples.extend_from_slice(frame);
    }

    fn emit_active(&mut self, trim_tail_silence: bool) -> SpeechChunk {
        if trim_tail_silence && self.silence_frames > self.tail_keep_frames {
            let trim_samples = (self.silence_frames - self.tail_keep_frames) * self.frame_samples;
            let keep = self.active_samples.len().saturating_sub(trim_samples);
            self.active_samples.truncate(keep);
        }

        let samples = std::mem::take(&mut self.active_samples);
        let start_ms = self.samples_to_ms(self.speech_start_sample);
        let end_ms = self.samples_to_ms(self.speech_start_sample + samples.len() as u64);
        let id = self.next_chunk_id;
        self.next_chunk_id += 1;

        self.reset_active();

        SpeechChunk {
            id,
            start_ms,
            end_ms,
            samples,
        }
    }

    fn reset_active(&mut self) {
        self.speaking = false;
        self.active_samples.clear();
        self.pre_roll.clear();
        self.speech_frames = 0;
        self.silence_frames = 0;
    }

    fn samples_to_ms(&self, samples: u64) -> u64 {
        (samples * 1000) / self.cfg.sample_rate.max(1) as u64
    }
}

/// Bir ses çerçevesinin RMS seviyesini dBFS olarak hesaplar.
pub fn frame_rms_dbfs(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return -120.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let rms = (sum_sq / samples.len() as f64).sqrt();
    if rms <= 1e-6 {
        -120.0
    } else {
        (20.0 * rms.log10()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gen_sine_16k(seconds: f32, freq_hz: f32, amp: f32) -> Vec<f32> {
        let len = (TARGET_SAMPLE_RATE as f32 * seconds).round() as usize;
        (0..len)
            .map(|i| {
                let t = i as f32 / TARGET_SAMPLE_RATE as f32;
                amp * (2.0 * std::f32::consts::PI * freq_hz * t).sin()
            })
            .collect()
    }

    fn gen_silence_16k(seconds: f32) -> Vec<f32> {
        vec![0.0; (TARGET_SAMPLE_RATE as f32 * seconds).round() as usize]
    }

    #[test]
    fn slices_synthetic_sine_separated_by_silence() {
        let vad = Box::new(EnergyVad::default());
        let mut slicer = SpeechSlicer::new(vad, SlicerConfig::default());

        // 0.5s sessizlik + 1.0s konusma + 1.0s sessizlik + 1.2s konusma + 0.8s sessizlik
        let mut audio = Vec::new();
        audio.extend(gen_silence_16k(0.5));
        audio.extend(gen_sine_16k(1.0, 440.0, 0.25));
        audio.extend(gen_silence_16k(1.0));
        audio.extend(gen_sine_16k(1.2, 520.0, 0.25));
        audio.extend(gen_silence_16k(0.8));

        let mut chunks = slicer.push_samples(&audio);
        if let Some(last) = slicer.flush() {
            chunks.push(last);
        }

        assert_eq!(chunks.len(), 2, "2 ayri konusma dilimi bekleniyordu");
        assert!(chunks[0].start_ms >= 250 && chunks[0].start_ms <= 520);
        assert!(chunks[0].end_ms >= 1450 && chunks[0].end_ms <= 1700);
        assert!(chunks[1].start_ms >= 2250 && chunks[1].start_ms <= 2550);
        assert!(chunks[1].end_ms >= 3650 && chunks[1].end_ms <= 3900);
    }

    #[test]
    fn enforces_max_slice_cap_around_10_seconds() {
        let vad = Box::new(EnergyVad::default());
        let mut slicer = SpeechSlicer::new(vad, SlicerConfig::default());

        // 24 saniyelik kesintisiz konusma -> 10s + 10s + ~4s dilimleri.
        let speech = gen_sine_16k(24.0, 440.0, 0.3);
        let mut chunks = slicer.push_samples(&speech);
        if let Some(last) = slicer.flush() {
            chunks.push(last);
        }

        assert_eq!(chunks.len(), 3);
        assert!(chunks[0].duration_ms() <= 10_050);
        assert!(chunks[1].duration_ms() <= 10_050);
        assert!(chunks[0].duration_ms() >= 9_900);
        assert!(chunks[1].duration_ms() >= 9_900);
        assert!(chunks[2].duration_ms() >= 3_800);
    }

    #[test]
    fn ignores_brief_transient_click() {
        let vad = Box::new(EnergyVad::default());
        let mut slicer = SpeechSlicer::new(vad, SlicerConfig::default());

        let mut audio = gen_silence_16k(0.5);
        audio.extend(gen_sine_16k(0.06, 440.0, 0.4)); // 60 ms tik
        audio.extend(gen_silence_16k(1.0));

        let mut chunks = slicer.push_samples(&audio);
        if let Some(last) = slicer.flush() {
            chunks.push(last);
        }

        assert!(chunks.is_empty());
    }
}
