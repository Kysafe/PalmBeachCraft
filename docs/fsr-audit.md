# Audyt FSR — Bevy 0.20.1

## Zakres i pewność ustaleń

Przegląd statyczny `fsr.rs`, `ffx_vk.rs`, `render_engine/mod.rs` oraz dokładnych
źródeł Bevy 0.20.1. Nie jest to walidacja GPU capture ani pomiar kosztu SDK.
Nie potwierdzono przyczyny 46 FPS Off / 38 FPS Native, Quality i Performance.

## Przepływ

1. Ustawienia wybierają skalę: Native 1.0, Quality 0.67, Performance 0.50.
   `sync_post_settings` zmienia komponent FsrUpscale, reset historii, prepass
   głębi/ruchu i jitter. FSR temporalne wymaga runtime; istnieje spatial fallback.
2. `extract_fsr` przenosi konfigurację do render world i ustawia
   MainPassResolutionOverride. To ograniczenie obszaru renderowania, nie obietnica,
   że wszystkie tekstury zostaną zaalokowane w mniejszym rozmiarze.
3. Exclusive `sync_ffx_contexts` ustala konteksty i rozdzielczości. `sync_views`
   rozróżnia brak zmian, zmianę render size i odtworzenie kontekstu. GPU idle
   występuje przy zmianie presetu/niszczeniu kontekstu, nie bezwarunkowo przy
   każdej stabilnej klatce. Pozostaje mutex wspólny z wywołaniami SDK.
4. `prepare_fsr_view` ustawia override, mip bias, jitter i uniformy fallbacku.
   Uniformy fallbacku są zapisywane również wtedy, gdy SDK działa; to dodatkowa
   praca, lecz bez pomiaru nie przypisujemy jej kilku ms straty.
5. W Bevy prepass stosuje viewport z MainPassResolutionOverride; przygotowanie
   view uniforms używa override także do jittera. Zatem nie znaleziono dowodu,
   że sam prepass ignoruje skalowanie. Wymagany GPU capture, by potwierdzić wszystkie
   draw/dispatch w używanym presecie i niestandardowych shaderach.
6. FSR działa w Core3d EarlyPostProcess po MainPass. Nasze BSL/cloud post są za nim;
   mogą nadal kosztować pełną rozdzielczość. Obniżenie skali nie przyspiesza
   automatycznie całej klatki, UI, CPU ani wszystkich efektów.
7. Temporalna ścieżka wymaga MSAA Off, prepass depth/motion, STORAGE_BINDING na
   obu teksturach, poprawnych wymiarów i zakończenia warm-upu. Jeśli te warunki
   nie są spełnione, wykonywany jest fallback przestrzenny, o ile pipeline gotowy.
8. SDK dostaje color/depth/motion, render/output size, jitter i reset. Reverse-Z
   infinite jest zadeklarowane w flagach kontekstu. Bevy zapisuje wektory ruchu
   jako bieżące minus poprzednie UV; kod FSR mnoży przez ujemne wymiary render size
   (odwrócenie kierunku i przejście do pikseli). Pełna poprawność jittera,
   historii, ekspozycji i ruchu wymaga testu obrazu/GPU capture.
9. Własny bufor Vulkan dodawany jest przez RenderContext::add_command_buffer;
   w Bevy ta funkcja najpierw flushuje poprzedni encoder. Kod zawiera przejścia
   zasobów i barierę po zapisie compute. Nie zmieniono barier ani mutexów.

## Potwierdzony błąd naprawiony

Konstruktor FsrUpscale i compute_render_and_target_size ograniczały skalę do 0.99,
chociaż Native AA i ekstrakcja dopuszczały 1.0. Native nie było więc konsekwentnie
natywne; przy późniejszej zmianie ustawień skala mogła zostać podniesiona do 1.0
w głównym świecie i ponownie obniżona w przygotowaniu renderowania.

Oba ograniczenia zmieniono na 1.0. Przy Native zachowujemy dokładne rozmiary,
również nieparzyste (np. 3440 × 1377), zamiast zaokrąglać je w dół do parzystych.
Quality/Performance nadal stosują dotychczasową kwantyzację parzystych wymiarów.
To poprawka spójności Native, nie udowodnione rozwiązanie spadku FPS.

## Diagnostyka rzeczywistej ścieżki

Z `PBC_CPU_PROFILE=1` nowe linie `[fsr-audit]` po zmianie ścieżki/wymiarów pokazują:
- `temporal SDK dispatched`: API SDK zwróciło sukces (nie oznacza pomiaru GPU),
- `spatial fallback`: wybrano gotowy pipeline fallbacku,
- render size i output size przekazane przez ścieżkę FSR.

Napis providera w HUD sam w sobie nie potwierdza wykonania temporalnego SDK w
każdej klatce. Nowy log odróżnia wybór providera od rzeczywistego dispatchu.
Brak wpisu może oznaczać także brak gotowego pipeline/MSAA lub niewykonywanie
systemu — nie traktować braku wpisu jako sukcesu. Przy wielu kamerach zakres
Local jest wspólny dla instancji systemu i może logować częściej.

## Pozostałe ryzyka / testy

- Reactive i transparency/composition masks przekazywane są jako puste zasoby.
  Może to pogarszać temporalną rekonstrukcję szkła/wody; nie dowodzi problemu FPS.
- Spatial fallback FSR 3/4 wykonuje dodatkowy pełnorozdzielczy pass refine. Nie
  należy utożsamiać go z wykonaniem temporalnego algorytmu FSR 3/4.
- Po nieudanym dispatchu post_process_write zostało już pobrane. Gdy fallback
  pipeline nie jest jeszcze gotowy, funkcja może wyjść bez zapisania destination.
  To kandydat na błąd przejściowych klatek, nie potwierdzenie stałej straty FPS.
- HUD GPU spans nie obejmuje gwarantowanie własnego bufora SDK. Samo niskie GPU
  busy albo krótki raportowany zakres nie potwierdza małego kosztu FSR.
- Potrzebne porównanie Off / Native / Quality / Performance po rozgrzewce,
  z Unlimited, identycznym widokiem i wybraną wersją SDK. Sprawdzić nowe linie
  ścieżki i rozmiarów oraz scope dispatch_upscale/sync_ffx_contexts/sync_views.
- RenderDoc/PIX lub odpowiedni profiler GPU powinien potwierdzić viewporty,
  rozmiary depth/motion, kolejność i czas dispatchów oraz prezentację; najpierw
  test statycznej sceny, następnie ruch kamery, szkło, woda i resize okna.

## Walidacja

Dwa testy rzeczywistej funkcji kwantyzacji uruchomiono w izolacji przez rustc:
PASS (Native, nieparzyste rozmiary, skalowanie i granice). Dodano test konstruktora
w projekcie. Rustfmt/diff check przechodzą. Pełna kompilacja i testy obrazu nadal
nieprzeprowadzone lokalnie z powodu brakujących zależności rejestru.
