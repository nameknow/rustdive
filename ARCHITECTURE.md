# RustDive — Sistem Mimarisi ve Uygulama Planı

## 1. Kapsam ve Kesin Sınırlar
- **Platform:** Android 11+ (ARM64 `arm64-v8a`), Shizuku (ADB `shell` yetkisi, root gerektirmez).
- **Hibrit Motor YOK:** Kullanıcı tek bir aktif sağlayıcı seçer (`Gemini` veya `DeepSeek`). Her sağlayıcının altında bağımsız `API Key` ve serbest metin `Model ID` alanı bulunur (örn. `gemini-2.5-flash-lite`, `gemini-3.5-flash-lite`, `deepseek-chat`, `deepseek-reasoner`).
- **Arka Plan Çalışma YOK:** VirtualDisplay, bildirim dinleyici, zamanlanmış görev veya clipboard izleyicisi kapsam dışıdır.
- **Minimalist Tasarım:** Tek bir sade Jetpack Compose ayar/başlatma ekranı + ekran üstünde ince yüzen cam çubuk (Skydive tarzı).

---

## 2. Proje Dizin Yapısı
```text
rustdive/
├── rust-core/                  # Rust çekirdek kütüphanesi (cdylib + rlib)
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs              # UniFFI / JNI dışa aktarımları
│       ├── config.rs           # ProviderConfig (Gemini/DeepSeek, api_key, model_id, max_steps)
│       ├── xml_pruner.rs       # uiautomator XML -> kompakt [id] element haritası (%85-90 token tasarrufu)
│       ├── tools.rs            # Tool tanımları, JSON şemaları ve batch_actions parser
│       ├── providers/
│       │   ├── mod.rs          # LlmProvider trait
│       │   ├── gemini.rs       # Gemini REST generateContent (functionDeclarations + opsiyonel vision)
│       │   └── deepseek.rs     # DeepSeek OpenAI-uyumlu /v1/chat/completions (tools)
│       ├── agent.rs            # Tool-calling döngüsü, geçmiş sıkıştırma, döngü koruyucu
│       └── bridge.rs           # Android DeviceExecutor & StatusCallback arayüzü
├── android-app/                # Minimal Kotlin + Jetpack Compose kabuğu
│   ├── build.gradle.kts
│   ├── settings.gradle.kts
│   └── app/src/main/
│       ├── AndroidManifest.xml
│       └── java/com/rustdive/app/
│           ├── MainActivity.kt         # Sade ayarlar: Shizuku, Overlay izni, API/Model ID, Başlat/Durdur
│           ├── OverlayService.kt       # Yüzen çubuk: Metin girişi, Mikrofon (STT), Canlı adım yazısı, Durdur
│           ├── SpeechHelper.kt         # Android ücretsiz SpeechRecognizer (TR/EN) -> metne çevirici
│           ├── ShizukuExecutor.kt      # Shizuku UserService / Shell köprüsü (uiautomator, input, am, screencap)
│           ├── ShizukuShellService.kt  # AIDL tabanlı Shizuku UserService
│           └── RustBridge.kt           # JNI / UniFFI bağlantısı
└── .github/workflows/
    └── build-apk.yml           # cargo test + cargo-ndk (arm64-v8a) + Gradle assembleDebug -> APK artifact
```

---

## 3. Token ve İstek Optimizasyon Mimarisi

### 3.1. İlk Tur (Zero-Waste Başlangıç)
İlk API isteğinde **ekran görüntüsü ve UI XML gönderilmez**. Yalnızca şunlar gider:
1. Kısa sistem talimatı
2. Kullanıcının komutu
3. O an açık olan uygulamanın paket/aktivite adı (`dumpsys window` ile tek satır, ~30 token)

Model, görevi doğrudan `open_app` veya `run_shell` ile başlatabiliyorsa ilk ekrana hiç bakmadan aksiyon alır.

### 3.2. Rust XML Budayıcı (`xml_pruner.rs`)
`uiautomator dump` çıktısı genelde 30–60 KB ham XML'dir. Rust `quick-xml` parser'ı bunu anında temizler:
- Görünmeyen, boş, etkileşimsiz ve kapsayıcı (`FrameLayout`, `LinearLayout` vb. metinsiz) düğümleri atar.
- Her anlamlı düğüme kısa tamsayı ID atar ve merkez koordinatını Rust belleğinde saklar (`HashMap<u32, (i32, i32)>`).
- Modele sadece şu kompakt formatı gönderir (~1–2 KB):
```text
[1] "Ara" (edit, click)
[2] "Ayarlar" (click)
[3] "Wi-Fi" (click)
```
Model `tap_id(2)` dediğinde Rust bunu yerel haritadan `(x, y)` koordinatına çevirip Shizuku'ya yollar.

### 3.3. Sürgülü Geçmiş Sıkıştırma (Context Pruning)
- Sohbet geçmişinde **yalnızca en son** `get_ui_tree` veya `take_screenshot` çıktısı tam tutulur.
- Bir önceki turların eski UI ağaçları ve ekran görüntüleri geçmişten silinip tek satırlık özetle (`"[eski ekran ağacı temizlendi]"`) değiştirilir. Böylece 10. adımda bile token tüketimi katlanmaz.

### 3.4. Çoklu Aksiyon Paketleme (`batch_actions`)
Model, ardışık kesin adımları (örn. `[tap_id(1), type_text("hava durumu"), press_key("ENTER")]`) **tek API isteğinde** gönderebilir. Gereksiz gidiş-dönüş (round-trip) sayısı %50+ azalır.

---

## 4. Tam Yetkili Araç Seti (On-Demand Tool-Calling)

| Araç | Ne Zaman Çağrılır? | Shizuku / Sistem Karşılığı |
| --- | --- | --- |
| `get_ui_tree()` | Ekrandaki butonları/metinleri görmek gerektiğinde | `uiautomator dump /dev/tty` -> Rust `xml_pruner` |
| `take_screenshot()` | Sadece UI ağacı yetersizse (görsel, ikon, harita, canvas) ve model vision destekliyorsa | `screencap -p` -> ölçeklenmiş JPEG (max 720px, q=60) |
| `tap_id(id)` | `get_ui_tree` çıktısındaki `[id]` öğesine tıklama | `input tap <x> <y>` |
| `tap_xy(x, y)` | Ham koordinata tıklama (screenshot sonrası) | `input tap <x> <y>` |
| `long_press(x, y, ms)` | Uzun basma | `input swipe x y x y ms` |
| `swipe(x1, y1, x2, y2, ms)` | Kaydırma / geri jesti | `input swipe x1 y1 x2 y2 ms` |
| `type_text(text)` | Metin girişi (Türkçe karakter destekli clipboard+paste fallback) | `input text` veya clipboard + `KEYCODE_PASTE` |
| `press_key(key)` | `HOME`, `BACK`, `ENTER`, `DEL`, `RECENTS` | `input keyevent <code >` |
| `open_app(package_or_name)` | Uygulamayı doğrudan açma (ana ekranda aramadan) | `monkey -p <pkg> 1` / `am start` |
| `run_shell(command)` | Tam yetkili kestirme (ayar, intent, paket listesi, dosya vb.) | Shizuku `shell` execution |
| `batch_actions(actions)` | Birden fazla aksiyonu tek turda sırayla çalıştırma | Sıralı yerel yürütme |
| `wait_ms(ms)` | Sayfa yüklenmesi bekleme | Yerel sleep (max 5000ms) |
| `ask_user(question)` | Ödeme/silme/gönderme onayı veya netleştirme gerektiğinde | Yüzen çubukta onay/cevap kutusu |
| `finish(summary)` | Görev tamamlandığında | Yüzen çubukta tek satır sonuç |

---

## 5. Geliştirme Fazları
1. **Faz 1 — Rust Core + Birim Testler:** `xml_pruner`, `tools`, `gemini.rs`, `deepseek.rs`, `agent.rs` (context pruner + loop guard + batch_actions) ve mock executor ile `cargo test` doğrulaması.
2. **Faz 2 — Android + Shizuku + Rust Köprüsü:** Minimal Jetpack Compose ayar ekranı, Shizuku `UserService` bağlantısı, `cargo-ndk` + JNI/UniFFI entegrasyonu.
3. **Faz 3 — Yüzen Çubuk + Ücretsiz STT + Canlı Akış:** `OverlayService` (metin girişi, `SpeechRecognizer` mikrofon butonu, adım adım canlı durum yazısı, anlık Durdur butonu) ve Türkçe karakter güvenli `type_text`.
4. **Faz 4 — GitHub Actions CI & APK Doğrulama:** Her push'ta otomatik `cargo test` + `arm64-v8a` `.so` derlemesi + imzalı debug APK çıktısı.
