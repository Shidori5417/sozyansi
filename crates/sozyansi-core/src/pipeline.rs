//! Ses akışı -> yeniden örnekleme -> VAD dilimleme -> sınırlı kanal -> transkripsiyon işçisi.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

use crate::CoreError;
use crate::resampler::Resampler;
use crate::segment::{MergeConfig, TranscriptLog, TranscriptSegment};
use crate::vad::{SpeechChunk, SpeechSlicer, VadEngine};

/// Boru hattı işçisinin her konuşma dilimini işlemek için uyguladığı arayüz.
pub trait SpeechTranscriber: Send {
    fn transcribe_chunk(
        &mut self,
        chunk: &SpeechChunk,
    ) -> Result<Vec<TranscriptSegment>, CoreError>;
}

/// Boru hattından kullanıcı arayüzüne veya CLI'a akan olaylar.
#[derive(Debug, Clone)]
pub enum PipelineEvent {
    /// Bir konuşma dilimi VAD tarafından kesilip işçi kuyruğuna eklendi.
    SliceQueued {
        chunk_id: u64,
        start_ms: u64,
        end_ms: u64,
    },
    /// İşçi bir segmenti başarıyla yazıya döktü.
    Segment(TranscriptSegment),
    /// Ölümcül olmayan transkripsiyon hatası (akış devam eder).
    Warning(String),
}

/// Ses boru hattı yapılandırması.
#[derive(Debug, Clone, Copy)]
pub struct PipelineConfig {
    pub input_sample_rate: u32,
    pub input_channels: usize,
    /// Ses üreticisi ile transkripsiyon işçisi arasındaki sınırlı kanal kapasitesi.
    pub channel_capacity: usize,
    pub merge: MergeConfig,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            input_sample_rate: 48_000,
            input_channels: 2,
            channel_capacity: 16,
            merge: MergeConfig::default(),
        }
    }
}

/// Tamamlanan boru hattının oturum özeti.
#[derive(Debug, Clone)]
pub struct PipelineSummary {
    pub raw_segments: Vec<TranscriptSegment>,
    pub merged_segments: Vec<TranscriptSegment>,
    pub chunks_processed: u64,
    pub warnings: Vec<String>,
}

/// Ses parçalarını alıp yeniden örnekleyen, VAD ile dilimleyen ve arka plan
/// transkripsiyon işçisine sınırlı kanal üzerinden gönderen boru hattı.
pub struct AudioPipeline {
    resampler: Resampler,
    slicer: SpeechSlicer,
    chunk_tx: Option<SyncSender<SpeechChunk>>,
    event_rx: Receiver<PipelineEvent>,
    worker: Option<JoinHandle<PipelineSummary>>,
    resample_scratch: Vec<f32>,
}

impl AudioPipeline {
    pub fn start(
        cfg: PipelineConfig,
        vad: Box<dyn VadEngine>,
        slicer_cfg: crate::vad::SlicerConfig,
        mut transcriber: Box<dyn SpeechTranscriber>,
    ) -> Result<Self, CoreError> {
        let resampler = Resampler::new(cfg.input_sample_rate, cfg.input_channels)?;
        let slicer = SpeechSlicer::new(vad, slicer_cfg);
        let (chunk_tx, chunk_rx) = mpsc::sync_channel::<SpeechChunk>(cfg.channel_capacity.max(1));
        let (event_tx, event_rx) = mpsc::channel::<PipelineEvent>();
        let merge_cfg = cfg.merge;

        let worker = thread::Builder::new()
            .name("sozyansi-worker".into())
            .spawn(move || {
                let mut log = TranscriptLog::new();
                let mut chunks_processed = 0u64;
                let mut warnings = Vec::new();

                while let Ok(chunk) = chunk_rx.recv() {
                    chunks_processed += 1;
                    let _ = event_tx.send(PipelineEvent::SliceQueued {
                        chunk_id: chunk.id,
                        start_ms: chunk.start_ms,
                        end_ms: chunk.end_ms,
                    });
                    match transcriber.transcribe_chunk(&chunk) {
                        Ok(segs) => {
                            for mut seg in segs {
                                if seg.text.trim().is_empty() {
                                    continue;
                                }
                                // Göreli segment zamanlarını ses akışı zaman eksenine oturt.
                                if seg.end_ms == 0 && seg.start_ms == 0 {
                                    seg.start_ms = chunk.start_ms;
                                    seg.end_ms = chunk.end_ms;
                                } else {
                                    seg.start_ms = chunk.start_ms.saturating_add(seg.start_ms);
                                    seg.end_ms = chunk
                                        .start_ms
                                        .saturating_add(seg.end_ms)
                                        .min(chunk.end_ms.max(chunk.start_ms));
                                }
                                // Olaya, kimliği (id) atanmış kayıtlı kopyayı gönder; aksi halde
                                // alıcı tarafta özet ile olaylar eşleşmez (düz modda çift yazdırma).
                                log.push(seg);
                                if let Some(stored) = log.raw().last() {
                                    let _ = event_tx.send(PipelineEvent::Segment(stored.clone()));
                                }
                            }
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            warnings.push(msg.clone());
                            let _ = event_tx.send(PipelineEvent::Warning(msg));
                        }
                    }
                }

                let raw_segments = log.raw().to_vec();
                let merged_segments = log.merged(&merge_cfg);
                PipelineSummary {
                    raw_segments,
                    merged_segments,
                    chunks_processed,
                    warnings,
                }
            })?;

        Ok(Self {
            resampler,
            slicer,
            chunk_tx: Some(chunk_tx),
            event_rx,
            worker: Some(worker),
            resample_scratch: Vec::with_capacity(4096),
        })
    }

    /// Ham interleaved `f32` PCM verisini boru hattına besler.
    pub fn push_interleaved(&mut self, interleaved: &[f32]) -> Result<(), CoreError> {
        self.resample_scratch.clear();
        self.resampler
            .process_into(interleaved, &mut self.resample_scratch);
        if self.resample_scratch.is_empty() {
            return Ok(());
        }
        let chunks = self.slicer.push_samples(&self.resample_scratch);
        self.send_chunks(chunks)
    }

    /// Bekleyen tüm olayları engellemeden (non-blocking) tüketir.
    pub fn drain_events(&self) -> Vec<PipelineEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Olay alıcısına doğrudan erişim (canlı akış döngüleri için).
    pub fn events(&self) -> &Receiver<PipelineEvent> {
        &self.event_rx
    }

    /// Akışı sonlandırır, bekleyen sesi boşaltır ve işçinin bitmesini bekler.
    pub fn finish(mut self) -> Result<PipelineSummary, CoreError> {
        let tail = self.resampler.flush();
        if !tail.is_empty() {
            let chunks = self.slicer.push_samples(&tail);
            self.send_chunks(chunks)?;
        }
        if let Some(last) = self.slicer.flush() {
            self.send_chunks(vec![last])?;
        }

        // Kanalı kapat ki işçi döngüsü sonlansın.
        self.chunk_tx.take();

        let summary = match self.worker.take() {
            Some(handle) => handle
                .join()
                .map_err(|_| CoreError::Transcription("Transkripsiyon işçisi panikledi".into()))?,
            None => PipelineSummary {
                raw_segments: Vec::new(),
                merged_segments: Vec::new(),
                chunks_processed: 0,
                warnings: Vec::new(),
            },
        };
        Ok(summary)
    }

    fn send_chunks(&self, chunks: Vec<SpeechChunk>) -> Result<(), CoreError> {
        let Some(tx) = &self.chunk_tx else {
            return Err(CoreError::ChannelClosed(
                "Boru hattı zaten kapatıldı".into(),
            ));
        };
        for chunk in chunks {
            tx.send(chunk)
                .map_err(|_| CoreError::ChannelClosed("Transkripsiyon işçisi kapandı".into()))?;
        }
        Ok(())
    }
}
