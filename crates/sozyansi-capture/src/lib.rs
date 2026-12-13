//! SözYansı ses yakalama katmanı.
//!
//! Linux'ta PipeWire (`libpipewire-0.3`) üzerinden varsayılan ses çıkışının
//! monitörünü veya belirli bir uygulamanın (`Stream/Output/Audio`) çıkışını
//! gerçek zamanlı ses thread'inde bellek ayırma/kilit olmadan yakalar.

#[cfg(all(target_os = "linux", feature = "pipewire"))]
mod pipewire_backend;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};

use thiserror::Error;

/// Varsayılan PipeWire yakalama örnekleme hızı (48 kHz).
pub const CAPTURE_SAMPLE_RATE: u32 = 48_000;
/// Varsayılan PipeWire yakalama kanal sayısı (stereo).
pub const CAPTURE_CHANNELS: u16 = 2;

/// Yakalama katmanı hataları.
#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("PipeWire desteği bu derlemede etkin değil veya Linux dışı platformda çalışılıyor")]
    UnsupportedPlatform,

    #[error("PipeWire başlatma hatası: {0}")]
    Backend(String),
}

/// Yakalanacak ses hedefi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureTarget {
    /// Varsayılan çıkış aygıtının monitör akışı (sistemdeki tüm ses).
    DefaultMonitor,
    /// Belirli bir uygulama veya düğüm adı (ör. `firefox`, `mpv`).
    Application(String),
}

/// Keşfedilen PipeWire ses düğümü bilgisi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioNodeInfo {
    pub id: u32,
    pub serial: Option<String>,
    pub name: String,
    pub description: String,
    pub media_class: String,
    pub app_name: Option<String>,
    pub process_binary: Option<String>,
}

impl AudioNodeInfo {
    /// Kullanıcı sorgusunun bu düğümle eşleşip eşleşmediğini denetler.
    pub fn matches_query(&self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return false;
        }
        [
            Some(self.name.as_str()),
            Some(self.description.as_str()),
            self.app_name.as_deref(),
            self.process_binary.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|field| field.to_ascii_lowercase().contains(&q))
    }
}

/// Yakalama motoru yapılandırması.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub target: CaptureTarget,
    pub sample_rate: u32,
    pub channels: u16,
    /// Gerçek zamanlı ses thread'i ile tüketici arasındaki kilitlenmesiz halka kapasitesi (örnek).
    pub ring_capacity_samples: usize,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            target: CaptureTarget::DefaultMonitor,
            sample_rate: CAPTURE_SAMPLE_RATE,
            channels: CAPTURE_CHANNELS,
            ring_capacity_samples: CAPTURE_SAMPLE_RATE as usize * CAPTURE_CHANNELS as usize * 2,
        }
    }
}

/// Yakalama akışından UI/CLI'a bildirilen durum olayları.
#[derive(Debug, Clone)]
pub enum CaptureEvent {
    Nodes(Vec<AudioNodeInfo>),
    Connected(String),
    Waiting(String),
    Error(String),
    Fatal(String),
}

/// Ses thread'i ile tüketici arasında paylaşılan atomik sayaçlar.
#[derive(Debug, Default)]
pub struct CaptureStats {
    pub capturing: AtomicBool,
    pub frames_captured: AtomicU64,
    pub dropped_samples: AtomicU64,
}

impl CaptureStats {
    pub fn snapshot(&self) -> (bool, u64, u64) {
        (
            self.capturing.load(Relaxed),
            self.frames_captured.load(Relaxed),
            self.dropped_samples.load(Relaxed),
        )
    }
}

/// Ses yakalama oturumu tutamacı.
pub struct CaptureSession {
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    inner: pipewire_backend::PipeWireSession,
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    _stub: std::marker::PhantomData<()>,
    pub stats: Arc<CaptureStats>,
}

impl CaptureSession {
    /// PipeWire yakalama akışını başlatır.
    pub fn start(
        cfg: CaptureConfig,
    ) -> Result<(Self, SampleConsumer, mpsc::Receiver<CaptureEvent>), CaptureError> {
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        {
            pipewire_backend::start_session(cfg)
        }
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        {
            let _ = cfg;
            Err(CaptureError::UnsupportedPlatform)
        }
    }

    /// Çalışan yakalama oturumunu düzgün biçimde durdurur.
    pub fn shutdown(&mut self) {
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        self.inner.shutdown();
    }
}

/// Mevcut PipeWire ses çıkış/uygulama düğümlerini tek seferlik listeler.
pub fn list_audio_nodes(timeout: std::time::Duration) -> Result<Vec<AudioNodeInfo>, CaptureError> {
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    {
        pipewire_backend::list_nodes(timeout)
    }
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    {
        let _ = timeout;
        Err(CaptureError::UnsupportedPlatform)
    }
}

/// Yakalama thread'inden gelen interleaved `f32` örneklerini okuyan tüketici.
pub struct SampleConsumer {
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    rx: rtrb::Consumer<f32>,
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    _empty: (),
}

impl SampleConsumer {
    /// Halka tamponda hazır olan örnekleri `out` içine çeker; okunan örnek sayısını döndürür.
    pub fn drain_into(&mut self, out: &mut Vec<f32>, max_samples: usize) -> usize {
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        {
            let avail = self.rx.slots().min(max_samples);
            if avail == 0 {
                return 0;
            }
            if let Ok(chunk) = self.rx.read_chunk(avail) {
                let (a, b) = chunk.as_slices();
                out.extend_from_slice(a);
                out.extend_from_slice(b);
                let n = a.len() + b.len();
                chunk.commit_all();
                n
            } else {
                0
            }
        }
        #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
        {
            let _ = (out, max_samples);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_application_queries_case_insensitively() {
        let node = AudioNodeInfo {
            id: 42,
            serial: Some("105".into()),
            name: "alsa_output.pci-0000_00_1f.3.analog-stereo".into(),
            description: "Firefox".into(),
            media_class: "Stream/Output/Audio".into(),
            app_name: Some("Mozilla Firefox".into()),
            process_binary: Some("firefox".into()),
        };

        assert!(node.matches_query("firefox"));
        assert!(node.matches_query("MOZILLA"));
        assert!(node.matches_query("analog-stereo"));
        assert!(!node.matches_query("spotify"));
    }

    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    #[test]
    fn reports_unsupported_on_non_pipewire_build() {
        let res = CaptureSession::start(CaptureConfig::default());
        assert!(matches!(res, Err(CaptureError::UnsupportedPlatform)));
    }
}
