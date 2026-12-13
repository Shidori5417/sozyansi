//! Markdown, SRT ve WebVTT dışa aktarıcıları.

use std::fmt::Write as _;
use std::path::Path;

use crate::CoreError;
use crate::segment::TranscriptSegment;

/// Desteklenen dışa aktarma biçimleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Srt,
    Vtt,
}

impl ExportFormat {
    /// Dosya uzantısından biçimi çıkarır (`.md`, `.srt`, `.vtt`).
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "srt" => Some(Self::Srt),
            "vtt" => Some(Self::Vtt),
            _ => None,
        }
    }
}

/// Markdown başlık üstverisi.
#[derive(Debug, Clone)]
pub struct ExportMetadata {
    pub title: String,
    pub source: String,
    pub language: Option<String>,
}

impl Default for ExportMetadata {
    fn default() -> Self {
        Self {
            title: "SözYansı Oturum Notları".into(),
            source: "bilinmiyor".into(),
            language: None,
        }
    }
}

/// Milisaniyeyi SRT zaman damgasına çevirir (`HH:MM:SS,mmm`).
pub fn format_srt_time(ms: u64) -> String {
    let millis = ms % 1000;
    let total_secs = ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02},{millis:03}")
}

/// Milisaniyeyi WebVTT zaman damgasına çevirir (`HH:MM:SS.mmm`).
pub fn format_vtt_time(ms: u64) -> String {
    let millis = ms % 1000;
    let total_secs = ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    format!("{hours:02}:{mins:02}:{secs:02}.{millis:03}")
}

/// Milisaniyeyi okunur `[MM:SS]` veya `[HH:MM:SS]` damgasına çevirir.
pub fn format_clock_time(ms: u64) -> String {
    let total_secs = ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hours = total_secs / 3600;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Segmentleri SubRip (`.srt`) biçiminde metne dönüştürür.
pub fn to_srt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::new();
    for (idx, seg) in segments.iter().enumerate() {
        let start = format_srt_time(seg.start_ms);
        let end = format_srt_time(seg.end_ms.max(seg.start_ms + 1));
        let _ = writeln!(out, "{}", idx + 1);
        let _ = writeln!(out, "{start} --> {end}");
        let _ = writeln!(out, "{}", seg.text.trim());
        if let Some(tr) = seg.translated.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = writeln!(out, "{}", tr.trim());
        }
        out.push('\n');
    }
    out
}

/// Segmentleri WebVTT (`.vtt`) biçiminde metne dönüştürür.
pub fn to_vtt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for seg in segments {
        let start = format_vtt_time(seg.start_ms);
        let end = format_vtt_time(seg.end_ms.max(seg.start_ms + 1));
        let _ = writeln!(out, "{start} --> {end}");
        let _ = writeln!(out, "{}", seg.text.trim());
        if let Some(tr) = seg.translated.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = writeln!(out, "{}", tr.trim());
        }
        out.push('\n');
    }
    out
}

/// Segmentleri Markdown (`.md`) toplantı/oturum notuna dönüştürür.
pub fn to_markdown(segments: &[TranscriptSegment], meta: &ExportMetadata) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", meta.title);
    let _ = writeln!(out, "- **Kaynak:** `{}`", meta.source);
    if let Some(lang) = meta.language.as_deref().filter(|l| !l.is_empty()) {
        let _ = writeln!(out, "- **Dil:** `{lang}`");
    }
    let _ = writeln!(out, "- **Segment sayısı:** {}\n", segments.len());
    let _ = writeln!(out, "## Transkript\n");

    if segments.is_empty() {
        let _ = writeln!(out, "_Konuşma segmenti kaydedilmedi._");
        return out;
    }

    for seg in segments {
        let ts = format_clock_time(seg.start_ms);
        let _ = writeln!(out, "- **[{ts}]** {}", seg.text.trim());
        if let Some(tr) = seg.translated.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = writeln!(out, "  - *Çeviri:* {}", tr.trim());
        }
    }
    out
}

/// Verilen dosya yoluna uzantısına göre dışa aktarım yazar.
pub fn export_to_path(
    path: &Path,
    segments: &[TranscriptSegment],
    meta: &ExportMetadata,
) -> Result<ExportFormat, CoreError> {
    let fmt = ExportFormat::from_path(path).ok_or_else(|| {
        CoreError::InvalidAudioFormat(format!(
            "Desteklenmeyen çıktı uzantısı: {} (.md, .srt veya .vtt kullanın)",
            path.display()
        ))
    })?;
    let content = match fmt {
        ExportFormat::Markdown => to_markdown(segments, meta),
        ExportFormat::Srt => to_srt(segments),
        ExportFormat::Vtt => to_vtt(segments),
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(fmt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_segments() -> Vec<TranscriptSegment> {
        vec![
            TranscriptSegment {
                id: 1,
                start_ms: 1_250,
                end_ms: 4_500,
                text: "Hello local audio.".into(),
                translated: Some("Merhaba yerel ses.".into()),
                language: Some("en".into()),
            },
            TranscriptSegment {
                id: 2,
                start_ms: 3_661_005,
                end_ms: 3_665_200,
                text: "Second line after one hour.".into(),
                translated: None,
                language: Some("en".into()),
            },
        ]
    }

    #[test]
    fn formats_srt_correctly() {
        let srt = to_srt(&sample_segments());
        assert!(srt.contains(
            "1\n00:00:01,250 --> 00:00:04,500\nHello local audio.\nMerhaba yerel ses.\n"
        ));
        assert!(srt.contains("2\n01:01:01,005 --> 01:01:05,200\nSecond line after one hour.\n"));
    }

    #[test]
    fn formats_vtt_correctly() {
        let vtt = to_vtt(&sample_segments());
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.250 --> 00:00:04.500\nHello local audio.\n"));
        assert!(vtt.contains("01:01:01.005 --> 01:01:05.200\nSecond line after one hour.\n"));
    }

    #[test]
    fn formats_markdown_correctly() {
        let meta = ExportMetadata {
            title: "Test Notları".into(),
            source: "demo.wav".into(),
            language: Some("en".into()),
        };
        let md = to_markdown(&sample_segments(), &meta);
        assert!(md.contains("# Test Notları"));
        assert!(md.contains("- **Kaynak:** `demo.wav`"));
        assert!(md.contains("- **[00:01]** Hello local audio."));
        assert!(md.contains("  - *Çeviri:* Merhaba yerel ses."));
        assert!(md.contains("- **[01:01:01]** Second line after one hour."));
    }

    #[test]
    fn exports_by_extension_to_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out/notlar.srt");
        let fmt = export_to_path(&path, &sample_segments(), &ExportMetadata::default()).unwrap();
        assert_eq!(fmt, ExportFormat::Srt);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("00:00:01,250 --> 00:00:04,500"));
    }
}
