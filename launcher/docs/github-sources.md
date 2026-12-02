# Zasoby GitHub + lokalne EXE / Google Drive

## Testowanie teraz

1. Zbuduj `cargo build --release --bin palmbeachcraft --bin pbc-server`.
2. Uruchom `launcher/Launcher.cmd`. Nie musisz pakować gry Pythonem.
3. Wybierz **0.1** lub **latest**. W razie potrzeby wskaż folder zawierający
   oba EXE (`target/release`), a nie katalog główny projektu.
4. Kliknij **ZAINSTALUJ**. Potrzebny jest internet i publiczne repozytorium.
5. **GRAJ** uruchamia zainstalowaną kopię offline. **Aktualizuj** ponownie pobiera
   bieżące zasoby i kopiuje EXE, również jeśli wersja ma już instalację.

Obie pozycje wskazują na `Kysafe/PalmBeachCraft`, ref `main`.
0.1 używa `%APPDATA%\PalmbeachCraft\010`; latest używa osobnego `latest`.
Launcher ustawia PBC_DATA_DIR na wybrany folder dla procesu gry, więc latest
nie przekierowuje danych do wersji zaszytej w EXE. Bezpośrednie uruchamianie EXE
z latest poza launcherem nie zapewnia tej izolacji.

Każda instalacja rozwiązuje gałąź do commita GitHub API, pobiera archiwum tego
commita i wypakowuje wyłącznie zasoby, licencje, paczki/mods oraz vendor DLL.
Nie wykonuje kodu z pobranego repozytorium ani nie pobiera zapisów czy ustawień.
Wybrany commit zapisuje w zainstalowanym `game-build.json` (`resourceCommit`).
ZIP repozytorium jest pobierany w całości, ale tylko dozwolone pliki trafiają
do instalacji; to jeszcze nie jest pobieranie różnicowe. Lokalne, ignorowane
przez Git tekstury/paczki nie pojawią się na GitHubie automatycznie.

## Wybieranie gałęzi dla starszych wersji

W `launcher/versions.json` zmień `source.ref` danej wersji na nazwę gałęzi,
tagu lub SHA commita. Zmiana tego pola nie zmienia wersji EXE — zgodność buildu
z zasobami musi zapewnić autor wydania. Na razie 0.1 i latest są kanałami testowymi
z tymi samymi zasobami main. Dodając wersje, używaj unikalnych numerycznych id.

Zainstalowany launcher ma własny katalog w AppData/Launcher/versions.json;
nie aktualizuje go automatycznie z GitHuba. Po zmianie katalogu uruchom launcher
z projektu i zainstaluj/aktualizuj — zapisze zaktualizowaną kopię launchera.

## EXE z Google Drive

Domyślnie `source.binaries.type` to `local`. Gdy przygotujesz wydanie:

1. Zrób ZIP z `palmbeachcraft.exe` i `pbc-server.exe` bez podfolderu.
2. Wrzuć ZIP na Google Drive, udostępnij do pobierania bez logowania.
3. Policz SHA256: `Get-FileHash .\binaries.zip -Algorithm SHA256`.
4. W danym `source` zmień `binaries` na obiekt z polami:
   - `type`: `https-zip`
   - `url`: bezpośredni link HTTPS zwracający bajty ZIP
   - `sha256`: pełna suma SHA256 tego ZIP.

Nie wpisano fikcyjnego linku: dopóki nie skonfigurujesz URL i sumy, używane są
lokalne EXE. Zwykły link strony podglądu Drive nie wystarcza. Publiczny adres
`https://drive.google.com/uc?export=download&id=ID_PLIKU` może zwracać ZIP,
ale Drive potrafi zamiast tego zwrócić stronę potwierdzenia/limit pobrań.
Launcher nie omija logowania, limitów ani stron potwierdzających. W takim przypadku
walidacja sumy zgłosi błąd i instalacja nie zostanie zmieniona. Wymagany jest
faktycznie działający bezpośredni download. Każde nowe wydanie wymaga nowej sumy.

## Bezpieczeństwo i ograniczenia

- Zaufanie do zasobów opiera się na HTTPS i wybranym repozytorium/commicie;
  lokalnie wygenerowane hashe nie stanowią podpisu wydawcy.
- ZIP binarny wymaga sumy z zaufanego katalogu launchera.
- Wypakowywanie odrzuca niebezpieczne ścieżki i duplikaty; limit to 8 GiB
  wypakowanych dozwolonych plików / 100000 plików. Pobieranie archiwum nie ma
  jeszcze limitu bajtów, tylko timeout, i wymaga wolnego miejsca na dysku.
- Nie ma automatycznej aktualizacji przy GRAJ; aktualizacja jest jawna.
- Istniejące paczki/mods są seed-only: nie zostaną nadpisane przy aktualizacji.
- GitHub API może zwrócić limit zapytań. Prywatne repozytoria nie są obsługiwane.
- Brak pełnego rollbacku wieloplikowej instalacji; marker niekompletnej instalacji
  wymaga ponowienia po przerwaniu podmiany plików.

## Checklista Windows (do wykonania)

- Instalacja obu kanałów z lokalnymi EXE, w tym ze ścieżki ze spacjami.
- Weryfikacja folderów 010/latest, procesu EXE i oddzielnych zapisów.
- Gra offline po instalacji i po usunięciu lokalnego źródła EXE.
- Aktualizacja do nowego commita, zachowanie ustawień/zapisów/paczek.
- Brak EXE, nieistniejąca gałąź, przerwana sieć, limit API, za mało miejsca.
- ZIP EXE: poprawna/błędna suma, HTML z Drive, brak serwera.
- Próba ZIP z ../, duplikatami i przekroczonym limitem; instalacja bez zmian.

W środowisku Linux nie uruchomiono Windows Forms ani PowerShell 5.1.
