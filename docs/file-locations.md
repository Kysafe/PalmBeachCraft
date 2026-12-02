# Mapa plików gry i launchera — referencja diagnostyczna

Stan przeglądu kodu: **2026-12-02**. Aktualizuj ten plik przy dodawaniu nowej
lokalizacji, zasobu, eksportu lub providera instalacji. To mapa kodu i zasad
pakowania, **nie automatyczny raport z uruchomionego komputera** ani manifest
wszystkich pojedynczych tekstur. Autorytatywne zachowanie znajduje się w źródłach
wskazanych poniżej; nie zakładaj, że wszystkie tryby instalacji są identyczne.

## 1. Jak ustalić rzeczywiste ścieżki

Skróty używane w tabelach:

- **REPO** — katalog z głównym `Cargo.toml` gry.
- **DATA** — wybrany katalog danych wersji; klient ustawia go jako CWD.
- **BASE** — katalog `PalmbeachCraft` w danych użytkownika.
- **EXE_DIR** — katalog uruchomionego pliku gry; nie zawsze jest równy DATA.
- **ASSETS** — `DATA/assets`; ścieżki przekazywane do Bevy AssetServer są
  zwykle względne wobec ASSETS, a nie DATA.

### Klient gry (`src/runtime_paths.rs`, `src/main.rs`)

1. `PBC_DATA_DIR`, jeśli ustawiony, wybiera katalog danych i omija automatyczne
   kopiowanie zasobów. Musi zawierać `assets/shaders/voxel_shader.wesl`.
2. Bez override na Windows: `%APPDATA%/PalmbeachCraft/<wersja-bez-kropek>`.
   Wersja pochodzi z buildu Cargo: `0.1.0` → `010`. Zasoby mogą zostać skopiowane
   z sąsiedztwa EXE, pierwotnego CWD albo checkoutu nad `target/`.
3. Bez override na innych systemach: wybór istniejących zasobów obok EXE,
   w CWD albo w checkoutcie nad `target/`; brak automatycznego przenoszenia do XDG.
4. Po wyborze DATA klient ustawia CWD i podaje Bevy absolutną ścieżkę ASSETS.
   Na stderr wypisuje `PalmBeachCraft data directory: ...`.

### Launcher natywny (`launcher/src/backend.rs`, `launcher/src/main.rs`)

| System | BASE |
|---|---|
| Windows | `%APPDATA%/PalmbeachCraft` |
| Linux | `$XDG_DATA_HOME/PalmbeachCraft`, domyślnie `~/.local/share/PalmbeachCraft` |
| macOS | `~/Library/Application Support/PalmbeachCraft` |

Wersja **0.1** używa `BASE/010`, kanał **latest** używa `BASE/latest`.
Launcher ustawia zarówno CWD procesu gry, jak i `PBC_DATA_DIR` na DATA.
Nie uruchamiaj EXE z latest bez launchera, jeśli chcesz zachować tę izolację.
`.game-version` chroni przed kolizją numerycznych wersji po usunięciu kropek.

### Serwer (`src/main.rs`, `src/server.rs`)

`pbc-server` i tryb `--server` wychodzą do kodu serwera **przed** inicjalizacją
ścieżek klienta. Serwer używa własnego CWD — samo ustawienie `PBC_DATA_DIR` nie
przełącza go na DATA. Przy ręcznym uruchamianiu wybierz właściwy katalog roboczy.
Zapisuje światy przez `save_load`, tak samo jak klient. Nie uruchamiaj serwera
podczas naprawy jego instalacji.

## 2. Zasoby i pliki wykonywalne

| Ścieżka | Cel / kod odpowiedzialny | Zasada dystrybucji |
|---|---|---|
| `EXE_DIR/palmbeachcraft[.exe]` | Klient; `src/main.rs` | Binarium dla właściwego OS/architektury; instalator kopiuje do DATA |
| `EXE_DIR/pbc-server[.exe]` | Serwer; `src/server.rs` | Osobne binarium, wymagane przez obecne instalatory |
| `EXE_DIR/amd_fidelityfx_loader_vk.dll`, `amd_fidelityfx_upscaler_vk.dll` | Windows FidelityFX; `build.rs`, `src/render_engine/ffx_vk.rs` | Wymagane przez obecne instalatory Windows; dołączyć licencję AMD |
| `REPO/vendor/amd_fidelityfx/` | Źródło DLL i `LICENSE.txt` do buildu/pakowania | W cloud DLL trafiają do DATA, licencja do `licenses/AMD-FidelityFX.txt` |
| `ASSETS/shaders/` | Shadery WESL; renderer, sky, shader_pack | Zarządzane zasoby; kopiować całe drzewo, nie tylko plik kontrolny voxel_shader |
| `ASSETS/textures/` | Tekstury, środowisko, grafiki UI | Całe drzewo; `render_engine/environment_textures.rs` czyta również przez system plików |
| `ASSETS/textures/Logo/mainscreen.webp` | Logo menu gry; `src/ui_hud.rs` | Również osadzone podczas kompilacji nowego launchera |
| `ASSETS/fonts/` | Fonty i ich licencje | Launcher osadza VT323; zachować `OFL-VT323.txt` w dystrybucji |
| `ASSETS/music/` | Biblioteka muzyki; `src/audio.rs`, `src/main.rs` | Całe drzewo |
| `ASSETS/sounds/` | Efekty dźwiękowe | Całe drzewo |
| `ASSETS/video/` | Splash, klatki/wideo, `logo_audio.ogg`; `src/ui_mc.rs` | Całe drzewo, nie tylko MP4 |
| `ASSETS/creative_item_icons.zip` | Ikony przedmiotów; `src/resource_pack.rs` | Osadzane w EXE przez include_bytes; plik potrzebny przy kompilacji, pakowanie kopiuje również assets |
| `ASSETS/branding/` | Źródłowe JPG, przezroczyste PNG i ICO gry/serwera | ICO używane przez build Windows; PNG ikony osadzany w launcherze |
| `DATA/licenses/`, `DATA/LICENSE`, `DATA/README.md` | Informacje dystrybucyjne | Dołączać właściwe licencje; samo pakowanie nie daje prawa do redystrybucji |

FidelityFX szuka DLL kolejno przy EXE, w `EXE_DIR/vendor/amd_fidelityfx`,
`CWD/vendor/amd_fidelityfx`, CWD oraz katalogu vendor z checkoutu użytego podczas
kompilacji. W gotowej instalacji nie wolno polegać na ostatniej ścieżce.

## 3. Dane użytkownika — zachować przy naprawie/aktualizacji

Wszystkie poniższe ścieżki są względne wobec DATA klienta (dla serwera: jego CWD).

| Ścieżka | Zastosowanie / źródło | Pakowanie i aktualizacja |
|---|---|---|
| `settings.json` | Opcje gry; `src/settings.rs`, UI | Nie nadpisywać. Python/legacy mogą dołączyć ustawienia jako seed; native nie importuje ustawień |
| `resourcepacks/` | Paczki tekstur/shaderów; `resource_pack.rs`, `shader_pack.rs` | Opcjonalne seed-only; istniejące pliki pozostają nietknięte |
| `mods/<mod>/mod.toml` | Manifest moda; `src/modding.rs` | Opcjonalne seed-only |
| `mods/<mod>/blocks.json`, `recipes.json` | Definicje bloków/receptur | Jak wyżej, nie ograniczać pakowania tylko do tych dwóch plików |
| `inactive-shaderpacks/` | Katalog obsługiwany przez pakowanie/instalatory | Zachować; samo istnienie katalogu nie oznacza aktywowania shadera |
| `saves/<world-id>/world.json` | Metadane świata; `src/save_load.rs`, `src/server.rs` | Nigdy nie importować z wydania ani usuwać podczas naprawy |
| `saves/<world-id>/chunks/c_<cx>_<cz>.bin` | Zmiany chunków | Jak wyżej |
| `saves/<world-id>/thumbnail.png` | Miniatura świata; save_load, UI, player | Dane użytkownika |
| `screenshots/PalmBeachCraft-<timestamp>.png` | Zrzuty; `src/player/mod.rs` | Nie pakować |
| `schematics/wand_<stamp>.schem` oraz `.json` | Eksport zaznaczenia; `src/wand.rs` | Nie pakować, nie usuwać; katalog powstaje przy eksporcie |
| `benchmark-results/PalmBeachCraft-benchmark-<timestamp>-<stage>.txt` | Wyniki obu etapów; `src/benchmark.rs` | Nie pakować |
| `debug_reports/chunk-apply-<timestamp>-<pid>.log` | Profil CPU/chunk/FSR; `src/cpu_profile.rs` | Nie pakować; powstaje przy profilowaniu |
| `debug_reports/report_<date>_<clock>_<item>.txt` | Diagnostyka przedmiotów; `src/item_debug.rs` | Nie pakować |

**Ścieżki z ustawień:** `settings.resource_pack` może wskazywać katalog poza DATA,
w tym ścieżkę absolutną. `selected_pack` wybiera paczkę; domyślnie kod wskazuje
`Faithful 64x - Release 15.zip`, co nie gwarantuje obecności pliku w repozytorium.
Ścieżki typu `assets/minecraft/...` w `resource_pack.rs` to często **wpisy wewnątrz
ZIP-a**, nie osobne katalogi instalacji. Nie kopiować ich na podstawie samej nazwy.

**Fallback logu profilera:** gdy `DATA/debug_reports` jest niezapisywalny, logger
próbuje `<systemowy temp>/PalmBeachCraft-debug`. To nie jest archiwum całego Bevy
stdout/stderr. Panel logów nowego launchera ma ograniczony bufor w pamięci, a nie
osobny plik na dysku.

## 4. Launcher, metadane i pliki tymczasowe

| Lokalizacja | Znaczenie |
|---|---|
| `REPO/launcher/Cargo.toml`, `src/main.rs`, `src/backend.rs` | Niezależny projekt Rust; nie należy do głównego buildu gry |
| `REPO/launcher/target/release/pbc-launcher[.exe]` | Wynik kompilacji natywnego launchera |
| `versions.json` przy natywnym launcherze | Nadpisuje katalog wersji osadzony podczas buildu z `launcher/versions.json` |
| `BASE/Launcher/pbc-launcher.exe`, `NativeIcon.ico` | Kopia natywnego launchera instalowana przy starcie na Windows; plik z Pobranych nie jest potrzebny po udanej instalacji |
| `BASE/Launcher/versions.json` | Katalog przy zainstalowanym EXE; bootstrap zachowuje istniejącą konfigurację |
| `BASE/Launcher/bootstrap.lock`, `pbc-launcher.new.exe`, `pbc-launcher.previous.exe` | Blokada i pliki podmiany samego launchera; nie usuwać podczas instalacji |
| Pulpit / `PalmBeachCraft Launcher.lnk` | Skrót do natywnego EXE w AppData, tworzony przy braku; rzeczywisty pulpit może być przekierowany do OneDrive |
| `REPO/Build-All.bat` | Buduje grę, serwer i launcher; nie pakuje ani nie uruchamia aplikacji |
| `BASE/Launcher/native-settings.json` | Preferencje nowego launchera: nazwa, profilowanie, wersja, ścieżki, Local/Cloud |
| `BASE/Launcher/locks/<folder-wersji>.lock` | Blokada instalowania/uruchamiania przez natywny launcher |
| `DATA/.native-installed` | Potwierdzenie gotowości instalacji natywnej |
| `DATA/.native-source.json` | Tryb instalacji, wersja, SHA commita zasobów cloud |
| `DATA/.game-version` | Kontrola kolizji wersji |
| `DATA/.install-incomplete` | Znacznik przerwanej/trwającej podmiany; wymaga naprawy, nie ręcznego kasowania |
| `BASE/.native-stage-<pid>-<time>/` | Tymczasowe ZIP-y i przygotowana paczka; normalnie usuwane po operacji |
| `DATA/game-build.json` | Manifest Python/legacy: wersja, pliki, rozmiary, SHA256, seedOnly; native obecnie go nie generuje ani nie traktuje jako źródła prawdy |
| `DATA/.installed.json` | Potwierdzenie legacy PowerShell; nie zastępuje `.native-installed` |
| `BASE/Launcher/settings.json` | Preferencje legacy PowerShell, odrębne od native-settings |
| `BASE/Launcher/Launcher.cmd`, `*.ps1`, `Icon.ico`, `versions.json` | Kopia starego launchera instalowana przez PowerShell; native ma tam osobny `pbc-launcher.exe`, nie zastępuje skryptów |
| Menu Start / `PalmBeachCraft.lnk` | Skrót tworzony przez legacy; nie przełącza się sam na nowy EXE |
| `BASE/Launcher/install-<id>.json[.progress.json[.tmp]]` | Żądanie/status instalacji legacy |
| `BASE/.download-<id>/`, `.staging-<id>/` | Pobieranie i staging legacy |
| `DATA/<plik>.pbc-install-<id>` | Tymczasowa podmiana pliku legacy |
| `REPO/target/release/` | Build gry i serwera, nie kompletny pakiet zasobów |
| `REPO/dist/<nazwa>/` | Wynik narzędzia pakującego; nie katalog danych użytkownika |

Nie przenoś do paczek: stagingu, locków, preferencji launchera, markerów gotowości
pochodzących z innej instalacji ani danych użytkownika. Pozostałości po awarii
usuwać dopiero po upewnieniu się, że instalator/gra nie pracują.

## 5. Które miejsca w kodzie aktualizować przy rozbudowie

1. **Rozwiązywanie ścieżek klienta:** `src/runtime_paths.rs`.
2. **Źródła i kopiowanie native Local:** `launcher/src/backend.rs`, `install`.
3. **Allowlista ZIP cloud i binariów:** ten sam plik, `extract`.
4. **Legacy cloud:** `launcher/src/Get-GamePackage.ps1`, `Extract-Selected`.
5. **Allowlista/seedOnly legacy:** `launcher/src/Install-Game.ps1`.
6. **Paczka Python, manifest i seedOnly:** `tools/package_portable.py` oraz testy
   `tools/test_package_portable.py`.
7. **Zasoby wbudowane w build:** `include_bytes!` / `include_str!`, `build.rs`,
   `launcher/src/main.rs`, `src/resource_pack.rs`.
8. **Katalog wersji:** `launcher/versions.json` i katalog generowany przez packager.
9. **Usuwanie tła / regeneracja PNG i ICO:** `tools/prepare_icons.py` (oryginalne JPG pozostają bez zmian).
10. **Ikona EXE launchera Windows:** `launcher/build.rs` + `launcher/Icon.ico` (nie tylko ikona okna ustawiana w GUI).
11. **Bootstrap samego launchera Windows:** `launcher/src/bootstrap.rs`.
12. **Ta mapa** oraz odpowiednie instrukcje w `launcher/README.md`.

### Checklista nowego pliku/katalogu

- [ ] Ustalić: zasób zarządzany, domyślne dane seed-only, dane użytkownika czy cache?
- [ ] Określić bazę ścieżki: ASSETS, DATA, EXE_DIR, CWD serwera, temp czy ustawienie?
- [ ] Sprawdzić Local, GitHub Cloud, ZIP binariów i gotową paczkę — to różne drogi.
- [ ] Dopisać nowy top-level do allowlist, jeśli potrzebny. Podkatalogi `assets/`
      już są kopiowane rekurencyjnie; nie trzeba wyliczać każdej nowej tekstury.
- [ ] Określić nadpisywanie przy aktualizacji i zachowanie po przerwaniu operacji.
- [ ] Zachować pliki użytkownika; ewentualną migrację zaprojektować jawnie z backupem.
- [ ] Uwzględnić licencję, właściwy OS i architekturę binariów.
- [ ] Sprawdzić czystą instalację bez checkoutu oraz start z innego CWD.
- [ ] Sprawdzić naprawę z istniejącymi ustawieniami, światami i eksportami schematics.
- [ ] Zaktualizować testy, tę mapę i ewentualny format manifestu.

## 6. Szybka diagnostyka „plik zniknął / gra używa innego folderu”

1. Sprawdź ścieżkę procesu EXE, CWD i wpis `PalmBeachCraft data directory` w logu.
2. Sprawdź `PBC_DATA_DIR`; launcher ma wskazać wybraną instalację, nie checkout.
3. Sprawdź DATA/010 vs DATA/latest oraz ewentualne absolutne `resource_pack`.
4. Ustal, czy uruchomiono klienta czy serwer — zasady CWD są inne.
5. Sprawdź `.install-incomplete`, a następnie użyj naprawy właściwego launchera.
6. Dla cloud sprawdź ref w katalogu i commit w `.native-source.json`
   (legacy: `game-build.json`). Pliki ignorowane przez Git nie trafią z GitHuba.
7. Nie myl metadanych native z legacy ani wbudowanych w EXE zasobów z luźnymi plikami.
8. Raporty/ustawienia mogą ujawniać nazwę profilu systemowego i lokalne ścieżki;
   zanonimizuj je przed publikacją.
