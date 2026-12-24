# RustDive

Minimalist, sıfır maliyetli, **Shizuku** destekli, **Rust çekirdekli** Android AI ekran kontrol ajanı (sessiz Skydive alternatifi).

## Temel İlkeler
- **Sıfır Maliyet (BYOK):** Sunucu yok, abonelik yok. Kullanıcı kendi **Gemini** veya **DeepSeek** API anahtarını ve istediği **Model ID**'sini girer.
- **Arka Plan Otomasyonu Yok:** Yalnızca kullanıcı yüzen çubuktan komut verdiğinde çalışır.
- **Metin + Ücretsiz Ses→Metin (STT):** Yüzen çubukta yazarak veya Android'in yerleşik ücretsiz `SpeechRecognizer` motoruyla konuşup metne çevirerek komut verilir. Sesli yanıt / Gemini Live akışı yoktur.
- **Araç Çağırma (Tool-Calling) & Token Tasarrufu:** Her adımda körlemesine ekran görüntüsü + devasa XML gönderilmez. Model tam yetkili araçları **yalnızca gerektiğinde** çağırır ve çoklu adımları tek istekte (`batch_actions`) birleştirir.
- **Rust Core + Minimal Android UI:** Ajan döngüsü, XML budama (pruning), API istemcileri ve geçmiş sıkıştırma tamamen **Rust** içinde çalışır; Kotlin tarafı yalnızca ince bir ayar ekranı, yüzen çubuk ve Shizuku köprüsüdür.

Detaylı mimari, araç şemaları ve faz planı için [`ARCHITECTURE.md`](./ARCHITECTURE.md) dosyasına bakın.
