# SözYansı

**Bilgisayarından çıkan sesi yerel olarak yazıya döken canlı altyazı aracı.** Bulut yok; ses makinenden çıkmaz.

*Fully local live captions and transcripts for Linux PipeWire system or application audio, using whisper.cpp. Exports Markdown, SRT and VTT.*

![SözYansı dosya modu](docs/ekran.png)

*Görüntü, model olmadan çalışan sahte ASR arka ucuyla (`--sahte`) dosya modunu gösteriyor.*

## Ne yapar?

- Varsayılan ses çıkışını ya da tek bir uygulamayı (ör. Firefox) PipeWire üzerinden yakalar.
- Sesi 16 kHz'e çevirir, sessizliklerden böler ve yerel `whisper-server`'a (Vulkan ile GPU hızlandırmalı) gönderir.
- Altyazıyı terminalde canlı gösterir; oturum sonunda `.md`, `.srt` veya `.vtt` dosyası yazar.
- `sozyansi dosya` aynı işlemi bir WAV dosyası üzerinde yapar (PipeWire gerekmez).

## Kurulum

[Releases](../../releases) sayfasından arşivi indir. Linux sürümü canlı yakalama içerir ve sistemde PipeWire kurulu olmasını ister (`libpipewire-0.3`); Windows sürümünde yalnızca `dosya` komutu çalışır.

Yazıya dökme için bir Whisper modeli ve `whisper-server` gerekir:

```bash
curl -L -o ggml-base.bin https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin
whisper-server -m ggml-base.bin --host 127.0.0.1 --port 8178
```

Kaynaktan derlemek için (Linux'ta `libpipewire-0.3-dev`, `clang`, `pkg-config` gerekir):

```bash
cargo build --release
```

## Kullanım

```bash
sozyansi cihazlar                                   # ses çıkışları ve uygulamalar
sozyansi dinle --cikti notlar.md                    # sistem sesinden canlı altyazı
sozyansi dinle --uygulama firefox --cikti alt.srt   # yalnızca bir uygulama
sozyansi dosya kayit.wav --dil tr --cikti kayit.vtt # WAV dosyasından
sozyansi dosya kayit.wav --sahte --duz              # model olmadan dene
```

## Durum

İlk çalışan sürüm (v0.1). Ses işleme, dışa aktarma ve dosya modu test edildi. Canlı PipeWire yakalama CI'da derlenip test ediliyor ama gerçek bir masaüstü oturumunda henüz çalıştırılmadı. Çeviri (EN→TR) ve ekran üstü altyazı katmanı yol haritasında.

Mimari, `whisper-rs` seçeneği ve ayrıntılar: [docs/AYRINTILAR.md](docs/AYRINTILAR.md) · [docs/DURUM.md](docs/DURUM.md)

## Lisans

[MIT](LICENSE-MIT) veya [Apache-2.0](LICENSE-APACHE).
