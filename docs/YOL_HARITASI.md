# SözYansı Yol Haritası

Bu belge, MVP sonrasında planlanan genişleme adımlarını özetler.

## 1. Wayland Altyazı Katmanı (`sozyansi-overlay` — Stretch)
- **Hedef:** Hyprland ve diğer `wlroots` tabanlı Wayland kompozitörlerinde ekranın alt kısmında şeffaf, tıklama geçirgen (click-through) canlı altyazı katmanı.
- **Teknik yığın:**
  - `smithay-client-toolkit` + `wayland-client`
  - `zwlr_layer_shell_v1` (`Layer::Overlay`, alt kenar sabitleme, `keyboard_interactivity = None`)
  - Boş `wl_region` (`set_input_region(Some(&empty_region))`) ile tüm fare tıklamalarının alttaki pencereye geçmesi
  - İsteğe bağlı `cosmic-text` / `tiny-skia` yazılım çizimi (GPU bağımlılığı olmadan düşük gecikme)

## 2. EN → TR Çeviri Arka Ucu (`sozyansi-asr::Translator`)
- `Translator` trait'i `sozyansi-asr` içinde hazırdır ve `AsrPipelineAdapter` üzerinden satır içi çeviri alanını (`TranscriptSegment::translated`) doldurur.
- Planlanan uygulamalar:
  - Yerel `llama-server` (`arclm` / Vulkan) üzerinden düşük gecikmeli İngilizce → Türkçe çeviri istemcisi
  - Tamamen çevrimdışı NLLB / CTranslate2 veya küçük GGUF çeviri modeli desteği

## 3. Silero VAD (ONNX) Entegrasyonu (`sozyansi-core::vad::SileroPredictor`)
- Gürültülü müzik/oyun içi seslerde konuşma ile arka plan efektlerini daha iyi ayırmak için `ort` tabanlı `SileroPredictor` implementasyonu (`silero` Cargo feature flag'i altında).

## 4. Gömülü `whisper-rs` + Vulkan Paketleme
- Arch / CachyOS için `PKGBUILD` ve `whisper-rs/vulkan` derleme önkoşulları (`shaderc`, `vulkan-headers`, `cmake`, `clang`) belgelenecek.
