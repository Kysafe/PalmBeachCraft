# PalmBeachCraft Launcher

Osobny moduł launchera, niezależny od kodu gry w `../src/`.
Obecna implementacja: Windows PowerShell 5.1 + Windows Forms.

## Struktura

```text
launcher/
├── Launcher.cmd                # punkt wejścia — uruchom dwuklikiem
├── versions.json               # katalog wersji i lokalnych źródeł
├── src/
│   ├── Launcher.ps1             # interfejs, wybór wersji, uruchamianie gry
│   └── Install-Game.ps1         # osobny proces instalacji i naprawy
└── docs/
    └── windows-launcher.md     # instalacja, format katalogu, testy Windows
```

## Praca nad launcherem

1. Przygotuj paczkę gry zgodnie z dokumentacją poniżej.
2. Uruchom `launcher/Launcher.cmd` na Windows.
3. Zmieniaj interfejs w `src/Launcher.ps1`, a instalator w `src/Install-Game.ps1`.
4. Konfiguruj dostępne wersje w `versions.json`. Ścieżki źródeł są względne
   wobec katalogu `launcher/`, **nie** `launcher/src/`.
5. Po zmianach wykonaj checklistę testów Windows z dokumentacji.

Pakowanie z katalogu głównego repozytorium:

```powershell
python tools/package_portable.py --include-local-content
```

Packager zbiera kod z tego modułu. Paczka dystrybucyjna i zainstalowana kopia
launchera zachowują płaski układ plików — gracz nie potrzebuje repozytorium.
Nie umieszczaj tutaj EXE gry, paczek zasobów, zapisów ani wygenerowanych buildów.
Paczki wynikowe trafiają do `dist/`, a instalacje i dane użytkownika do AppData.

Testy pakowania (z głównego katalogu repozytorium):

```sh
python -m unittest discover -s tools -p test_package_portable.py
```

[Dokumentacja działania i checklista Windows](docs/windows-launcher.md)

## Granice modułu

- UI i wybór wersji: `src/Launcher.ps1`.
- Instalacja/naprawa oraz walidacja manifestu: `src/Install-Game.ps1`.
- Budowanie paczek gry: `../tools/package_portable.py`.
- Pobieranie z serwera/GitHub: jeszcze niezaimplementowane; przyszły provider
  powinien dostarczać zweryfikowaną lokalną paczkę do instalatora.
