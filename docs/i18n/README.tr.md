<p align="center">
  <img src="../../assets/icon-256.png" width="128" height="128" alt="Çilingir">
</p>

<h1 align="center">Çilingir</h1>

<p align="center">
  <b>Mac'inde NTFS diskleri menü çubuğundan oku ve yaz.</b><br>
  Ücretsiz ve açık kaynak. Çekirdek eklentisi ve macFUSE gerektirmez.
</p>

<p align="center">
  <a href="https://github.com/EnsPzr/cilingir/actions/workflows/ci.yml"><img src="https://github.com/EnsPzr/cilingir/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-GPL--2.0--or--later-blue" alt="GPL-2.0-or-later"></a>
</p>

<p align="center"><a href="../../README.md">English</a> · <b>Türkçe</b></p>

<p align="center">🇹🇷 Türkiye'de yapıldı</p>

> Adı üstünde: macOS'in NTFS disklerde kilitli tuttuğu yazmayı açar.

## Neden

macOS, Windows'un biçimlendirdiği (NTFS) diskleri okur ama onlara yazamaz. Bu uygulama
onları taktığın anda yazılabilir olarak bağlar.

<p align="center"><img src="../../assets/screenshot.png" alt="Menü çubuğu paneli: biri yazılabilir, biri salt okunur iki disk" width="330"></p>

## Özellikler

- **Otomatik:** harici NTFS diskler takınca yazılabilir bağlanır.
- **Menü çubuğu paneli:** boş alan, Finder'da açma, çıkarma.
- **NTFS olarak silme:** harici bir diski tümüyle, Windows'un açtığı bir NTFS diske çevirir.
- **Temkinli:** Windows'un uyku kipinde bıraktığı ya da güvenle çıkarılmamış disk salt okunur bağlanır, nedeni panelde yazar. Dahili disklere dokunulmaz.
- **67 dil:** sistem dilini izler; dişli menüsünden değiştirilir.
- **Çevrimdışı:** ağ portu açmaz, internete bağlanmaz.

## Kurulum

macOS 14 ya da üstü gerekir.

1. [Homebrew](https://brew.sh) ile kur:

   ```sh
   brew install --cask EnsPzr/tap/cilingir
   ```

   Ya da [Releases](https://github.com/EnsPzr/cilingir/releases) sayfasından `Cilingir.zip` dosyasını indir, aç ve **Çilingir**'i Uygulamalar'a taşı.

   Sonra uygulamayı aç. Apple geliştirici sertifikasıyla imzalı olmadığı için macOS ilk açılışta engeller: **Sistem Ayarları → Gizlilik ve Güvenlik**'te aşağı inip **Yine de Aç** de.
2. Menü çubuğundaki disk simgesine tıkla, **Servisi kur** de ve yönetici parolanı gir.
3. NTFS disk tak. macOS ilk seferde **Tam Disk Erişimi** ister: **Ayarları aç** de, Finder'da seçili gelen "Cilingir Service"ni listeye sürükle ve anahtarını aç. Disk kendiliğinden bağlanır.

Yeni sürüm kurup servisi güncellediğinde "Cilingir Service"i o listeden silip yeniden eklemen
gerekir: macOS izni tam olarak o derlemeye bağlar.

Kaldırmak için: dişli menüsü → **Servisi kaldır**, sonra uygulamayı sil.

### Kaynaktan derleme

[Rust](https://rustup.rs) ve Xcode komut satırı araçlarıyla (`xcode-select --install`):

```sh
git clone https://github.com/EnsPzr/cilingir
cd cilingir
./build.sh          # dist/Çilingir.app üretir
```

## Bilmen gerekenler

- **Yeni bir yazılım.** Disk imajlarıyla sınandı, fiziksel disklerle deneyim henüz az. Önemli verinin yedeği olsun.
- **Diski Windows'tan çekmeden önce mutlaka “Güvenle kaldır” de.** Yoksa disk burada salt okunur açılabilir: içinden kopyalarsın ama üzerine yazamazsın. Dosyaların silinmiş olmaz. Düzeltmek için diski Windows'a tak, yönetici olarak `chkdsk X: /f` çalıştır (X, diskin harfi) ve güvenle kaldır. Windows uyku kipindeyken ya da Hızlı Başlangıç ile kapatıldığında da aynısı olur; o zaman Hızlı Başlangıç'ı kapatıp Windows'u tam kapat.
- Mac'te de çekmeden önce **mutlaka çıkar**. Yazılanlar diske yaklaşık bir saniye sonra iner, NTFS günlüğü kullanılmaz.
- Dosya izinleri (`chmod`, `chown`) diske kaydedilmez.
- Günlük dosyası: `/var/log/cilingir.log`

Nasıl çalıştığı, testler ve dil ekleme: [İngilizce README](../../README.md#how-it-works).

## Lisans

[GPL-2.0-or-later](../../LICENSE); libntfs-3g bunu gerektiriyor.
