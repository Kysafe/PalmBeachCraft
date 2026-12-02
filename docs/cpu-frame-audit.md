# Audyt stałego kosztu klatki CPU

## Naprawa błędu kompilacji

`clear_unsupported_above` i `block_intersects_player` przywrócono dokładnie z
commitu bazowego. Usunięcie tych helperów wraz z synchronicznym meshowaniem było
błędem. Nie przywracamy synchronicznego meshowania. Dodano regresje dotyczące
kolizji stawianego bloku z graczem i usuwania kolumny kaktusa po utracie podpory.

## Ustalenia z kodu (nie wyniki profilowania)

| Obszar | Ustalenie |
| --- | --- |
| `stream_chunks` | Opróżnianie wyników jest ograniczone, ale niepuste `deferred_rebuilds` i `rebuild_queue` są przeglądane co klatkę, a kolejka przebudów sortowana. Niewidoczne chunki mogą więc kosztować czas CPU. Puste kolejki pomijają te pętle. |
| Skan załadowanego świata | Sweep LOD jest warunkowany zmianą chunka kamery/LOD, ewikcja zmianą chunka/promienia, a aktualizacja casterów ma własne warunki. Nie są to bezwarunkowe pełne skany w każdej klatce. |
| Multiplayer | `sync_multiplayer_block_edits` przechodzi po loaded i porównuje voxele dirty chunków. Bez połączenia z serwerem wraca przed tymi pętlami; nie wyjaśnia sufitu offline. |
| HUD | `refresh_hud` przechodzi po wszystkich DynamicText; nie wszystkie gałęzie są objęte ograniczeniem częstotliwości tekstu diagnostycznego. Trzeba zmierzyć także bez F3/F4, bo otwarty panel dodaje pomiary CPU i okresowe zapytania do alokatora GPU. |
| Ustawienia renderowania | `sync_quality_profile` i `sync_post_settings` pomijają większość pracy przy braku zmian. `update_shader_uniforms` używa progów zmian słońca/deszczu; nie odświeża wszystkiego bezwarunkowo. |
| Niebo/dzień | Aktualizacje ograniczone do 30 Hz. Zasoby WorldState/Transform/DayTime powodują konflikty dostępu pomiędzy niektórymi systemami, nawet gdy część z nich szybko wraca. |
| Deszcz | Wyłączony deszcz przypisywał tę samą Visibility w każdej klatce. Zamieniono przypisania na `set_if_neq`, żeby nie generować zbędnych oznaczeń zmiany. |
| Harmonogram | Update nie jest w całości `.chain()`; jawne łańcuchy dotyczą m.in. startu aplikacji i benchmarka. Mutowalne WorldState, ChunkEntityMap, Assets<Mesh>, Transform i zasoby HUD ograniczają współbieżność systemów, niezależnie od liczby workerów. Nie usuwamy zależności zapewniających poprawność. |
| Limiter | Domyślne ustawienie to VSync. `FrameLimit::Fps` używa sleep i do 1200 µs aktywnego oczekiwania w Last. Unlimited omija tę ścieżkę; AutoNoVsync jest żądaniem backendu, nie gwarancją braku oczekiwania sterownika. |
| FSR | Exclusive `sync_ffx_contexts` synchronizuje się przez mutex runtime. Jawne GPU idle jest używane m.in. przy niszczeniu/reorganizacji kontekstów, nie dowodzi oczekiwania w każdej stabilnej klatce. Nie wolno usuwać tych blokad w ciemno. |

Nie stwierdzono jeszcze, która z tych ścieżek odpowiada za sufit około 150 FPS.

## Pomiar na Windows / PowerShell

Zbuduj release, ustaw w grze limit **Unlimited**, nie zmieniaj innych ustawień
pomiędzy scenariuszami. Potem zamknij grę i uruchom:

```powershell
cargo build --release --bin palmbeachcraft
$env:PBC_CPU_PROFILE = "1"
.\target\release\palmbeachcraft.exe 2> cpu-empty.log
```

Powtórz osobno do `cpu-terrain.log` i `cpu-sky.log`. W każdej próbie przez co
najmniej 60 sekund stój bez ruchu po zakończeniu ładowania. Wyłącz F3/F4, ekwipunek
i menu. Pierwsza próba: pusty świat; druga: patrzenie na teren; trzecia: w niebo
w tym samym miejscu. Odrzuć linie z uruchamiania/ładowania świata. Zapisz także
ustawienia renderera, FSR, rozdzielczość i render distance.

Linie `[cpu-profile]` podają w ms avg/p95/p99/max dla 300 wywołań danego zakresu
**na danym wątku**. System może migrować między workerami, więc raporty per-thread
nie są wspólnym oknem 300 klatek. `frame_interval` to czas od początku klatki do
początku następnej, a `pace_frame_rate` obejmuje oczekiwanie limitera. Pomiar
`sync_ffx_contexts` obejmuje również oczekiwanie na mutex, `wait_gpu_idle` mierzy
jawne opróżnianie GPU (rzadkie wywołania mogą nie zebrać 300 próbek).

Instrumentacja jest domyślnie wyłączona. Aktywna używa lokalnych dla wątku buforów,
bez wspólnego zasobu ECS i bez blokady agregacji pomiędzy workerami. Logowanie i
zbieranie próbek ma narzut: sprawdź też FPS bez zmiennej środowiskowej:

```powershell
Remove-Item Env:PBC_CPU_PROFILE
```

Nie sumuj czasów: systemy mogą działać równolegle, a zakresy bywają zagnieżdżone
(np. światło wewnątrz streamingu). To czasy ścienne ciał wybranych systemów,
**nie** czas CPU procesu ani pomiar opóźnienia w kolejce schedulera. Jeśli
`frame_interval` jest duży, a te zakresy krótkie, dalszy krok to profilowanie
wątków aplikacji/Bevy i prezentacji przez WPR/WPA lub Tracy, a nie założenie,
że różnica jest na pewno czekaniem na GPU. Wewnętrzne systemy Bevy nie są tu
w całości instrumentowane.

## Walidacja tej zmiany

- Obie przywrócone funkcje porównano bajtowo z bazową implementacją.
- Test statystyk profilera uruchomiony bez zależności przez rustc: PASS.
- Regresje gracza dodane do testów projektu, wymagają pełnego buildu.
- Pełna kompilacja nadal wymaga niedostępnych lokalnie zależności (`bincode`
  jest pierwszym błędem rozwiązywania pakietów). Nie deklarujemy poprawy FPS
  ani pełnego przejścia kompilacji na podstawie tych kontroli.
