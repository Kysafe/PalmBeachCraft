# Odbiór gotowych chunków — koszt i zatrzymywanie kolejki

## Ustalenia z kodu

- Przy domyślnym chunk_update_limit=2 każda z dwóch kolejek (nowy chunk,
  przebudowa) ma osobno maksymalnie dwie próby zastosowania na klatkę. To nie
  gwarantuje czterech pomyślnych zastosowań: odrzucone wyniki też zajmują próby.
- Budżet 2,2 ms w grze jest wspólny: zaczyna się przed utrzymaniem świata,
  odebraniem wyników workerów, sortowaniem, integracją i dispatchowaniem.
  Nowe chunki mogą nie dostać żadnej próby, jeżeli wcześniejsza praca go zużyje.
- Nowe chunki są stosowane przed gotowymi przebudowami. Przed przebudowami
  dochodzi także przygotowanie kolejki i snapshotów do workerów.
- Jedna pilna przebudowa może przekroczyć budżet. Budżet jest miękki: światło
  granic ani pojedyncza integracja nie są przerywane w połowie.
- Nowy chunk wykonuje na wątku systemu aktywację płynów i propagate_border_for_chunk.
  Ta ostatnia skanuje wspólne granice po całej wysokości, a potem propaguje światło
  BFS. Nie ma dowodu, że jest to dominujący koszt, dopóki nie zobaczymy pomiaru.
- Zmiany światła unieważniają także sąsiadów, zwiększając liczbę rebuildów.

Nie zwiększono limitów ani nie zmieniono kolejności/semantyki zastosowania.

## Nowa diagnostyka

Uruchom release z `PBC_CPU_PROFILE=1`. Oprócz dotychczasowych linii pojawiają się
`[chunk-apply]`, około raz na sekundę, również przy niewielu zastosowaniach.
Agregacja jest Local w systemie, więc nie rozpada się na workery wykonujące ECS.
Nie przechowuje listy wszystkich próbek; pamięć zależy od stałej liczby nazw.

Przykład uruchomienia w PowerShell:

```powershell
cargo build --release --bin palmbeachcraft
$env:PBC_CPU_PROFILE = "1"
.\target\release\palmbeachcraft.exe 2> chunk-apply.log
```

Przez 30–60 s leć po nowym terenie z 32 chunkami zasięgu, potem zatrzymaj się na
30–60 s i poczekaj na opróżnienie kolejki. Zamknij F3/F4 podczas pomiaru, żeby
ograniczyć jego narzut. Prześlij cały log. Bez profilera sondy nie odczytują zegara,
nie zbierają statystyk i nie logują (pozostają sprawdzenia włączenia oraz pola
Option w gotowych wynikach). Sam profiler ma narzut — porównaj również bez niego.

### Czas (n, avg_ms, max_ms)

- `generated_apply_total`: CPU-side zastosowanie jednego nowego chunka, od
  zaakceptowania wyniku do zakończenia zbierania unieważnień sąsiadów.
- `insert_and_fluid_activation`: wstawienie danych i aktywacja płynów.
- `border_lighting`: propagacja światła granic.
- `light_invalidation_collect`, `neighbor_invalidation_collect`: zbieranie
  kluczy kolejnych przebudów; końcowe unieważnienie całej partii jest poza nimi.
- `generated_assets_and_commands`: dodawanie Assets<Mesh> i kolejkowanie Commands.
- `rebuild_assets_and_commands`: analogiczny koszt przyjętej przebudowy.
- `generated_ready_wait`, `rebuild_ready_wait`: od chwili odebrania wyniku do
  listy ready do jego pobrania z listy. Nie obejmuje kanału wyników workerów;
  próbki obejmują również wyniki odrzucone przy próbie zastosowania. Wyniki
  usunięte przez wcześniejsze retain/ewikcję nie mają próbki oczekiwania.
- `before_generated_apply`: praca od startu stream_chunks do pierwszej pętli
  stosowania (jedna próbka na obsłużoną klatkę, nie na chunk).
- `rebuild_snapshot_dispatch`: pętla przygotowania i dispatchu snapshotów,
  bez wcześniejszej reorganizacji kolejki (również próbka na klatkę).

Zakresy są zagnieżdżone, nie należy ich sumować. `assets_and_commands` NIE mierzy
fizycznego transferu do GPU ani późniejszego wykonania odroczonych poleceń ECS.
Te koszty trzeba korelować z PostUpdate/Render z osobnych sond. Maksima nie muszą
pochodzić z tej samej klatki/chunka. Narzut sond podetapów wchodzi do zakresu total.

### Liczniki w oknie raportowania

- `generated_applied`, `rebuild_applied`: pomyślnie obsłużone wyniki.
- `*_budget_stops`: przerwanie przez budżet czasu, gdy zostały gotowe wyniki.
- `*_count_cap_stops`: wykorzystano wszystkie próby i zostały gotowe wyniki.
  Ta sytuacja może wystąpić także przy wyczerpanym czasie — liczniki nie są
  rozłącznym przypisaniem przyczyny spowolnienia.
- `generated_over_budget_finishes`: po pojedynczym zastosowaniu był już
  przekroczony wspólny budżet (nie znaczy, że sam chunk kosztował >2,2 ms).
- `generated_duplicate_drops`, `rebuild_stale_drops`, `rebuild_lod_drops`:
  odrzucone wyniki w pętlach odbioru. Nie obejmują odrzuceń przy odbiorze kanału.
- `lighting_changed_chunks`, `rebuild_keys_invalidated`: zakres pracy światła
  i liczba unieważnień, a nie liczba unikalnych chunków w całej sekundzie.
- `rebuilds_dispatched`, `frames`: dodatkowy kontekst przepustowości.
- `ready_generated`, `ready_rebuild`: stan na koniec ostatniej klatki okna;
  nie średnia ani maksimum. `cap_per_queue` i `budget_ms` to bieżące limity.

## Interpretacja

Wysokie count_cap_stops przy tanim apply i wolnym czasie wskazują limit liczby.
Budget_stops + wysoki before_generated_apply wskazują pracę przed integracją.
Wysoki border_lighting wskazuje kolejną konkretną ścieżkę do optymalizacji.
Wysoki czas ready przy licznych stale_drops wskazuje wykonywanie pracy tracącej
ważność. Tanie CPU-side apply nie wyklucza kosztownego późniejszego uploadu GPU.
To rozróżnienie zapobiega zdejmowaniu limitów w ciemno przy p99 około 143 ms.

## Walidacja

Test agregacji kosztów/spike'ów i dotychczasowy test statystyk profilera przeszły
w harnessie rustc wykorzystującym rzeczywiste moduły produkcyjne. Rustfmt parsuje
zmieniony main.rs; git diff --check przechodzi. Pełny cargo check nadal zatrzymuje
się na brakującym `bincode`. Brak lokalnego pomiaru runtime i brak potwierdzonej
wartości ms/chunk — takie wartości ma dostarczyć log z testowego komputera.
