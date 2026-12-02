> Aktualizacja 2026-12-02: opisane poniżej klamry harmonogramów są teraz osobnym
> opt-in: `PBC_PROFILE_RENDER_BARRIERS=1` razem z profilowaniem CPU. Zwykłe
> `--profile-cpu` nie dodaje barier render-setów. Audyt FSR i nowe logi:
> [rt-fsr-sync-audit.md](rt-fsr-sync-audit.md).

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

## Dalszy krok: PostUpdate i harmonogram renderera

Przy `PBC_CPU_PROFILE=1` rejestrowany jest teraz także `FrameProfilePlugin`.
Bez tej zmiennej nie dodaje systemów, zasobów ani zależności do harmonogramów.

Nowe zakresy w tym samym logu:

| Zakres | Co obejmuje |
| --- | --- |
| `schedule.PostUpdate` | Cały PostUpdate między osobnymi harmonogramami kontrolnymi, m.in. propagację transformacji, widoczność i pracę UI przypisaną do tej fazy. |
| `schedule.Render` | Cały Render, łącznie z przygotowaniem, render graph, wysłaniem pracy i prezentacją. Nie obejmuje wcześniejszego ExtractSchedule ani oczekiwania na przekazanie render world. |
| `render.ExtractCommands` | Zastosowanie poleceń ekstrakcji; **nie** czas samego ExtractSchedule. |
| `render.PrepareAssets`, `render.PrepareMeshes` | Okna przygotowania zasobów/meshów. |
| `render.PrepareViews_includes_acquire` | Przygotowanie widoków, w tym Bevy `prepare_windows`, które pobiera obraz swapchaina i może czekać. Nie jest to osobny pomiar acquire. |
| `render.Queue`, `render.PhaseSort`, `render.Prepare` | Kolejkowanie, sortowanie i przygotowanie zasobów renderowania. |
| `render.Render_includes_submit_present` | Render graph, submission i prezentacja w Bevy `render_system`. Nie jest to osobny pomiar present ani czas wykonania GPU. |
| `render.Cleanup` | Sprzątanie zasobów w tym secie, bez PostCleanup. |

Timery początku/końca korzystają z zasobów danego świata, a nie thread-local,
więc migracja systemu między wątkami nie gubi początku pomiaru. Agregacja logów
nadal odbywa się per-thread kończący zakres, jak w pozostałych sondach.

**Ograniczenie metody:** sondy zestawów są uporządkowane przed/po całym secie.
Mierzą okno wykonania obejmujące także opóźnienie zaplanowania sondy i potencjalnie
inną równoległą pracę. Wprowadzają bariery dla systemów tego setu i mają narzut.
Nie sumować tych okien ani nie utożsamiać ich z wyłącznym czasem danego systemu.
Pomiar całego PostUpdate/Render daje szerszy kontekst; konieczne jest również
porównanie FPS bez profilera. Nie zmieniono VSync, trybu prezentacji, limitu FPS
ani synchronizacji GPU. Nie ma tu jeszcze pomiaru czystego czasu oczekiwania na
prezentację — duże okno jest wskazówką do profilowania backendu/sterownika.

Uruchom osobno `cpu-empty.log`, `cpu-terrain.log`, `cpu-sky.log` zgodnie z instrukcją
powyżej. Zapisz 60 sekund stabilnej sceny bez F3/F4, bez poruszania się i bez
streamingu. Potem porównaj też tryb okienkowy i pełnoekranowy, nie zmieniając
rozdzielczości ani ustawień renderowania. To test hipotezy o kompozytorze, nie
potwierdzona poprawka. Nie oczekujemy sumy zakresów równej `frame_interval`, bo
renderowanie potokowe może nakładać się na pracę kolejnej klatki.

API i lokalizacje etapów sprawdzono w źródłach Bevy 0.20.1. Pełny build i runtime
pozostają do sprawdzenia w środowisku z zależnościami; `rustfmt` nie zastępuje
kontroli typów ani wykrywania cykli harmonogramu podczas uruchomienia.
