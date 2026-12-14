//! Zaman damgalı transkript segment modeli ve segment birleştirme mantığı.

use serde::{Deserialize, Serialize};

/// Zaman damgalı tekil transkript segmenti.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl TranscriptSegment {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// Ardışık segmentleri birleştirme kuralları.
#[derive(Debug, Clone, Copy)]
pub struct MergeConfig {
    /// İki segment arasındaki azami boşluk (ms).
    pub max_gap_ms: u64,
    /// Birleştirilmiş segmentin azami süresi (ms).
    pub max_duration_ms: u64,
    /// Birleştirilmiş segmentin azami karakter uzunluğu.
    pub max_chars: usize,
}

impl Default for MergeConfig {
    fn default() -> Self {
        Self {
            max_gap_ms: 600,
            max_duration_ms: 12_000,
            max_chars: 180,
        }
    }
}

/// Boş segmentleri eler, sınır kelime örtüşmelerini temizler ve uygun ardışık
/// segmentleri tek satırda birleştirir.
pub fn merge_segments(segments: &[TranscriptSegment], cfg: &MergeConfig) -> Vec<TranscriptSegment> {
    let mut merged: Vec<TranscriptSegment> = Vec::new();

    for seg in segments {
        let trimmed = seg.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut candidate = seg.clone();
        candidate.text = trimmed.to_string();
        candidate.translated = candidate
            .translated
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        if let Some(prev) = merged.last_mut()
            && should_merge(prev, &candidate, cfg)
        {
            prev.text = join_with_overlap(&prev.text, &candidate.text);
            if let Some(tr) = candidate.translated.as_deref() {
                match &mut prev.translated {
                    Some(prev_tr) => *prev_tr = join_with_overlap(prev_tr, tr),
                    None => prev.translated = Some(tr.to_string()),
                }
            }
            prev.end_ms = prev.end_ms.max(candidate.end_ms);
            continue;
        }

        merged.push(candidate);
    }

    for (idx, seg) in merged.iter_mut().enumerate() {
        seg.id = (idx + 1) as u64;
    }

    merged
}

fn should_merge(prev: &TranscriptSegment, next: &TranscriptSegment, cfg: &MergeConfig) -> bool {
    if ends_sentence(&prev.text) {
        return false;
    }
    let gap = next.start_ms.saturating_sub(prev.end_ms);
    if gap > cfg.max_gap_ms {
        return false;
    }
    let combined_end = prev.end_ms.max(next.end_ms);
    let combined_duration = combined_end.saturating_sub(prev.start_ms);
    if combined_duration > cfg.max_duration_ms {
        return false;
    }
    let combined_chars = prev.text.chars().count() + 1 + next.text.chars().count();
    combined_chars <= cfg.max_chars
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '.' | '!' | '?' | '…'))
}

/// İki sözcüğü büyük/küçük harf farkını yok sayarak karşılaştırır (Unicode, Türkçe dahil).
///
/// `eq_ignore_ascii_case` ş/ğ/ç/ö/ü ve İ/ı için çalışmaz. Dil bilinmediği için `I`, `İ`, `ı`
/// hepsi `i` olarak katlanır: İngilizce `I`/`i` ile Türkçe `I`/`ı` ve `İ`/`i` çiftleri birlikte
/// eşleşir. Fazladan eşleşme riski düşüktür, çünkü örtüşme birden çok ardışık sözcüğü ve
/// segment sınırını gerektirir.
fn words_match(a: &str, b: &str) -> bool {
    let fold = |s: &str| -> String {
        s.chars()
            .flat_map(|c| match c {
                'I' | 'İ' | 'ı' => 'i'.to_lowercase(),
                _ => c.to_lowercase(),
            })
            .collect()
    };
    fold(a) == fold(b)
}

/// Önceki metnin son sözcükleriyle sonraki metnin başlangıç sözcükleri örtüşüyorsa
/// tekrar eden kısmı düşerek birleştirir.
fn join_with_overlap(left: &str, right: &str) -> String {
    let left_words: Vec<&str> = left.split_whitespace().collect();
    let right_words: Vec<&str> = right.split_whitespace().collect();
    if left_words.is_empty() {
        return right.to_string();
    }
    if right_words.is_empty() {
        return left.to_string();
    }

    let max_k = left_words.len().min(right_words.len()).min(4);
    let mut overlap = 0usize;
    for k in (1..=max_k).rev() {
        let l_tail = &left_words[left_words.len() - k..];
        let r_head = &right_words[..k];
        if l_tail
            .iter()
            .zip(r_head.iter())
            .all(|(a, b)| words_match(a, b))
        {
            overlap = k;
            break;
        }
    }

    if overlap == 0 {
        format!("{left} {right}")
    } else if overlap >= right_words.len() {
        left.to_string()
    } else {
        let rest = right_words[overlap..].join(" ");
        format!("{left} {rest}")
    }
}

/// Oturum boyunca toplanan ham ve birleştirilmiş segment kaydı.
#[derive(Debug, Default, Clone)]
pub struct TranscriptLog {
    raw: Vec<TranscriptSegment>,
    next_id: u64,
}

impl TranscriptLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, mut segment: TranscriptSegment) {
        if segment.text.trim().is_empty() {
            return;
        }
        self.next_id += 1;
        segment.id = self.next_id;
        segment.text = segment.text.trim().to_string();
        self.raw.push(segment);
    }

    pub fn raw(&self) -> &[TranscriptSegment] {
        &self.raw
    }

    pub fn merged(&self, cfg: &MergeConfig) -> Vec<TranscriptSegment> {
        merge_segments(&self.raw, cfg)
    }

    pub fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(id: u64, start_ms: u64, end_ms: u64, text: &str) -> TranscriptSegment {
        TranscriptSegment {
            id,
            start_ms,
            end_ms,
            text: text.to_string(),
            translated: None,
            language: Some("en".into()),
        }
    }

    #[test]
    fn merges_adjacent_incomplete_segments_and_skips_empty() {
        let input = vec![
            seg(1, 0, 1200, "Merhaba dünya"),
            seg(2, 1300, 1400, "   "),
            seg(3, 1450, 2600, "bugün test yapıyoruz."),
            seg(4, 2800, 3900, "İkinci cümle ayrı kalmalı."),
        ];

        let out = merge_segments(&input, &MergeConfig::default());
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].id, 1);
        assert_eq!(out[0].start_ms, 0);
        assert_eq!(out[0].end_ms, 2600);
        assert_eq!(out[0].text, "Merhaba dünya bugün test yapıyoruz.");
        assert_eq!(out[1].id, 2);
        assert_eq!(out[1].text, "İkinci cümle ayrı kalmalı.");
    }

    #[test]
    fn deduplicates_boundary_overlap_words() {
        let input = vec![
            seg(1, 0, 1500, "we need local"),
            seg(2, 1600, 3000, "local captioning now."),
        ];
        let out = merge_segments(&input, &MergeConfig::default());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "we need local captioning now.");
    }

    #[test]
    fn respects_max_gap_and_max_chars() {
        let input = vec![
            seg(1, 0, 1000, "İlk parça"),
            seg(2, 5000, 6000, "Uzun boşluk sonrası"),
        ];
        let out = merge_segments(&input, &MergeConfig::default());
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn overlap_is_detected_across_turkish_case_differences() {
        // Şimdi / ŞİMDİ: ASCII dışı harflerde `eq_ignore_ascii_case` eşleşmezdi.
        assert_eq!(
            join_with_overlap("hadi Şimdi başlayalım", "ŞİMDİ BAŞLAYALIM dostum"),
            "hadi Şimdi başlayalım dostum"
        );
        // Noktalı/noktasız i: Işık / ışık / IŞIK / işik hepsi aynı sözcük sayılır.
        assert_eq!(
            join_with_overlap("çok güzel Işık", "ışık yeter"),
            "çok güzel Işık yeter"
        );
        assert_eq!(
            join_with_overlap("çok güzel ışık", "IŞIK yeter"),
            "çok güzel ışık yeter"
        );
        assert_eq!(
            join_with_overlap("İyi akşamlar", "iyi AKŞAMLAR"),
            "İyi akşamlar"
        );
        // İngilizce I / i de çalışmaya devam eder.
        assert_eq!(
            join_with_overlap("so I went", "i went home"),
            "so I went home"
        );
    }

    #[test]
    fn different_words_do_not_overlap() {
        assert_eq!(
            join_with_overlap("kapı açık", "kapı kapalı"),
            "kapı açık kapı kapalı"
        );
        assert_eq!(
            join_with_overlap("Şimdi", "Şimşek çaktı"),
            "Şimdi Şimşek çaktı"
        );
    }
}
