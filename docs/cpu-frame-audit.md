> Aktualizacja 2026-12-02: opisane poniżej klamry harmonogramów są teraz osobnym
> opt-in: `PBC_PROFILE_RENDER_BARRIERS=1` razem z profilowaniem CPU. Zwykłe
> `--profile-cpu` nie dodaje barier render-setów. Audyt FSR i nowe logi:
> [rt-fsr-sync-audit.md](rt-fsr-sync-audit.md).

# Audyt stałego kosztu klatki CPU

## Nagrywanie, wysyłanie i prezentacja

Zbuduj wersję z funkcją `frame_profile` i uruchom ją z sondami etapu klatki.
Do porównań scen możesz zamrozić pogodę, ustawiając także `PBC_PROFILE_CLEAR_WEATHER=1`.

```powershell
cargo build --release --features frame_profile --bin palmbeachcraft
$env:PBC_PROFILE_RENDER_SPLIT = "1"
.\target\release\palmbeachcraft.exe --profile-cpu
```

| Zakres | Pomiar |
| --- | --- |
| `split.encode` | Początek grafu renderowania do zakończenia nagrywania przebiegów, z odjęciem zagnieżdżonych wywołań submit. |
| `split.submit` | Suma wywołań `Queue::submit` w wgpu w trakcie grafu i po jego zakończeniu. |
| `split.present` | Czas wywołania `Queue::present` w wgpu. |
| `split.other` | Pozostała część mierzonego zakresu `split.total`, obejmująca m.in. kod między etapami, odczyty i sprzątanie. |
| `split.acquire_outside_total` | Czas pobierania obrazu swapchaina przed grafem renderowania. |
| `split.vk_acquire_inside_acquire` | Czas samego `vkAcquireNextImageKHR` zawarty w poprzednim pomiarze. |
| `split.submission_wait_inside_acquire` | Oczekiwanie Vulkan na zakończenie wcześniejszego użycia semafora, mierzone wewnątrz pobierania obrazu. |
| `split.windows_acquire_fence` | Oczekiwanie na ogrodzenie pobrania obrazu i jego reset po `vkAcquireNextImageKHR`. Ten wiersz wymaga dodatkowego spanu `vkWaitForFences/swapchain_acquire` wokół tych dwóch wywołań w testowej kopii wgpu-hal. |

Sondy mierzą czas ścienny po stronie CPU. Czas prezentacji oznacza
czas wywołania API. Fizyczne wyświetlenie obrazu następuje później.
Symulacja gry może nakładać się czasowo na renderowanie.
Domyślna diagnostyka GPU zachowuje pomiar czasu przebiegów. Surowe liczniki
potoku GPU można włączyć na starcie przez `PBC_RENDER_PIPELINE_STATS=1`.

Sondy `stage.*` mierzą odstęp między klatkami na wątku głównym
(`stage.interval`), harmonogram gry (`stage.main`) i harmonogram osobnego
wątku renderowania (`stage.render`). `stage.render_handoff` zawiera
`stage.extract`, czyli synchronizację i przenoszenie danych do świata renderera.
Pozostałą część przekazania klatki zajmuje czekanie na świat renderera i jego
ponowne wysłanie. Czasy CPU, GPU i przekazania mogą się nakładać.

`PBC_PROFILE_POST_SETS=1` dodaje osobne sondy zestawów systemów w
`PostUpdate`. Ich okna obejmują również czas zadań zależnych i oczekiwanie
na wykonanie sondy przez harmonogram. Porównania FPS wykonuj z tymi sondami
wyłączonymi. `PBC_PROFILE_SINGLE_EXECUTOR=main` pozwala porównać tryb wykonywania
harmonogramów gry z mniejszym narzutem dystrybucji zadań. Wartości `render`
i `all` obejmują także harmonogram renderowania i ekstrakcję.

### Skyblock na RX 6700 i Windows

Pomiar wykonany w oknie 1920×1080, bez limitu FPS i z wyłączonym FSR.
Raster używał presetu Minimal bez shaderów, cieni i bloom. W obu profilach
stojących nad tą samą wyspą wywołanie `vkAcquireNextImageKHR` zajmowało
około 0,07–0,08 ms, a oczekiwanie na wcześniejsze użycie semafora około 0,02 ms.
Większość czasu pobrania obrazu przypadała na ogrodzenie Windows po
`vkAcquireNextImageKHR`.

| Profil | Pobranie w Vulkan | Ogrodzenie Windows | Pobranie w DX12 | Cała klatka w Vulkan | Cała klatka w DX12 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Compatibility | 1,64 ms | 1,53 ms | 0,01 ms | 5,90 ms | 4,98 ms |
| Raster | 1,82 ms | 1,71 ms | 0,01 ms | 5,78 ms | 5,10 ms |

Zmiana bufora koloru na zwykły render target w obu profilach bez natywnego FSR
nie dała powtarzalnego zysku FPS na tej wyspie. Dodatkowy span do pomiaru
ogrodzenia był tylko w testowej kopii wgpu-hal. Obie ścieżki zachowały standardową
synchronizację backendu. Na tej karcie backend DX12 nie udostępnił funkcji
potrzebnych do działania Solari.

### Klatka DX12 po pobraniu obrazu

Porównanie na kopii World 4 z wyspą w kadrze. Okno 1920×1080, Unlimited,
FSR Off i Raster Minimal. Wyniki to średnie z ostatnich ośmiu partii po
300 próbek, po rozgrzaniu potoków. Odstęp klatki pochodzi z `stage.interval`.

| Profil | Główny harmonogram | PostUpdate | Harmonogram renderera | Odstęp klatki | FPS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Compatibility | 4,77 → 3,82 ms | 3,65 → 2,79 ms | 3,86 → 3,71 ms | 5,42 → 4,48 ms | 185 → 223 |
| Raster | 4,72 → 3,73 ms | 3,60 → 2,71 ms | 3,87 → 3,66 ms | 5,35 → 4,39 ms | 187 → 228 |

Przed zmianą graf renderowania wraz z prezentacją zajmował około 1,8 ms
czasu harmonogramu renderera. Kodowanie zajmowało około 0,31 ms,
`Queue::submit` około 0,81–0,82 ms, a prezentacja 0,12–0,13 ms. Przekazanie
świata do renderera zajmowało 0,46–0,47 ms, w tym 0,39–0,40 ms ekstrakcji.
Praca aplikacji i renderera częściowo się pokrywa.

Panele ustawień powstają podczas otwierania ustawień i zwalniają encje po
ich zamknięciu. Pozycje przewijania są odtwarzane przy ponownym wejściu do
panelu. Synchronizacja widoczności nie zgłasza już zmiany komponentu przy
tej samej wartości.

### Ekwipunek tworzony przy otwarciu i aktualizacje kamery

Kolejny pomiar na tej samej kopii World 4 w DX12. Ekwipunek był zamknięty.
Panel wraz z katalogiem przedmiotów jest tworzony przy otwarciu, a przy
zamknięciu zwalnia encje UI i zapamiętuje przewijanie. Kamera zgłasza zmianę
położenia, obrotu i FOV wtedy, gdy ich wartości się zmieniają.

| Profil | Odstęp klatki | FPS | Główny harmonogram po zmianie | Harmonogram renderera po zmianie |
| --- | ---: | ---: | ---: | ---: |
| Compatibility | 4,48 → 3,98 ms | 223 → 251 | 2,62 ms | 3,57 ms |
| Raster | 4,39 → 3,95 ms | 228 → 254 | 2,56 ms | 3,55 ms |

Oczekiwanie na zwrot świata renderera wzrosło do około 0,84–0,88 ms
po odjęciu ekstrakcji z `stage.render_handoff`. Harmonogram gry kończy
pracę wcześniej i czeka na zakończenie renderowania poprzedniej klatki.
Samo wywołanie `Queue::submit` zajmuje około 0,74 ms.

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
