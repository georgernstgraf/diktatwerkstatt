# AGENTS.md

Arbeitsregeln für dieses Repository. Globale Regeln stehen in
`~/.config/opencode/AGENTS.md` und `~/AGENTS.md` und gelten zusätzlich.

## Projekt

Diktatwerkstatt ist ein Diktierwerkzeug für Menschen, die professionelle Texte
schreiben, ohne zu tippen — **für Windows, Linux und macOS**: ein geteilter
Rust-Kern und drei dünne Plattformschalen. Nicht fokussiert steuern drei globale
Hotkeys (diktieren roh, diktieren poliert, pausieren/fortsetzen), im fokussierten
Fenster zusätzlich Space und Enter; **kein globaler Tastenhook**. Aufnahme,
Transkription über eine OpenAI-kompatible API, optionale Politur durch ein LLM,
Ausgabe über die Systemzwischenablage in jede Zielanwendung. Das Tray ist die
Bedienoberfläche; das Fenster dient dem Nachlesen, Polieren und **Korrigieren** —
wer dort eine Ansicht bearbeitet, liefert sie beim Verlassen in die
Zwischenablage, und ein Knopf **In die Zwischenablage** liefert den sichtbaren
Reiter jederzeit. FIFO der letzten Diktate, kein Archiv, keine Cloud außer der
ausdrücklich konfigurierten API.

## Knowledge Bootstrap

Vor jeder Aufgabe zuerst den Wissenseinstieg lesen:

0. `docs/ai/index.md` — OKF-Index des Bundes — **hier anfangen**
1. `docs/ai/HANDOFF.md` — **zuerst lesen, dann handeln**
2. `docs/ai/STATE.md` — was existiert, was nicht
3. `docs/ai/DOMAIN.md` — Tabellen, Invarianten, Abläufe
4. `docs/ai/DECISIONS.md` — Entscheidungen mit verworfener Alternative
5. `docs/ai/PITFALLS.md` — Fallstricke, bevor du einen Baustein anfasst
6. `docs/ai/INTEGRATION.md` — wie die Referenzprojekte es unter Windows, Linux und macOS lösen
7. `CONTEXT.md` — Vokabular (liegt außerhalb des Bundes)

Enthält `HANDOFF.md` offene Aufgaben, werden sie vor neuer Arbeit erledigt,
außer der Nutzer sagt ausdrücklich etwas anderes. Bei „weiter", „mach weiter",
„wo waren wir" ohne Rückfrage den Handoff lesen und handeln.

## Skill-Trigger

Diese Skills haben keinen Slash-Befehl; sie werden über natürliche Sprache
geladen:

- **knowledge-persistence** — „merk dir das", „remember", „don't forget",
  „save context", „persist knowledge", an einem Sitzungs-Checkpoint. Ergebnis ist
  dieses OKF-Bundle.
- **issue-workflow** — gilt **dauerhaft**: Issue-Bewusstsein, proaktiver
  Commit und Push mit Issue-Referenz, Abschlusskriterien. Die natürlichen
  Auslöser sind manuelle Overrides: „issue start" / „neues issue",
  „issue commit" / „checkpoint", „issue finish" / „issue fertig".
- **grilling** — „grill mich", „grill this plan", „hinterfrage das",
  „stress-test this". Für Entscheidungen, die teuer werden, wenn sie falsch
  sind; das Ergebnis gehört als Kommentar an das zugehörige Issue.

## Status

**Der Kern steht, die Schalen fehlen.** `crates/core` enthält seit 2026-11-21
die Domäne aus #4: die zwei Tabellen aus `DOMAIN.md`, das Arbeitsverzeichnis mit
`NNN.wav`/`NNN.txt`, den FIFO und die zehn Invarianten — jede mit einem Test in
`crates/core/tests/invarianten.rs`, der sie bricht, wenn man sie entfernt. Seit
#5 steht daneben die hardwarefreie Audioseite: `crates/core/src/audio/` mit
Hochpass, Stillemaß `Q`, Naht (Q-Gate, Pre-roll, Prompt-Carry-over, Echo-Trim)
und Fragmentierung, 73 portierte Tests aus `polished-recognition` und
`aitranscribe`. Seit #10 steht der Konverter: `deliver(markdown)` liefert das
semantische HTML-Fragment und den reinen Text, geordnete Listen als Text mit
ihren Ziffern, jedes andere Konstrukt als typisierter Fehler — der
`CF_HTML`-Umschlag bleibt Sache des Windows-Schreibers. Seit #6 (2026-12-02)
stehen die OpenAI-kompatiblen Clients im Kern: `stt.rs` (Transkription aus
`words[]`, Naht-Verdrahtung Pre-roll/Prompt/Echo-Trim, Retry-Leiter und
exponentieller Fragment-Backoff), `llm.rs` (Politur als ein Aufruf, nie
kürzen), `providers.rs` (Presets als Daten) und `secrets.rs` — synchron über
`ureq`/rustls, alle Tests gegen einen lokalen Mock auf 127.0.0.1, ohne
echtes Netz. Der echte Cloud-Test läuft später im End-to-End-Nutzertest.
Seit #8 (2026-12-02) steht der Fast Path im Kern: `capabilities.rs` (die
Fähigkeitsleiter als Datentypen, Degradationsregel zur sicheren Seite) und
`engine.rs` (reine Zustandsmaschine `IDLE`…`FEHLER` mit Effekten als Daten;
die `Engine` orchestriert `Store` + `Transcribe`/`Polish`-Traits — die
ureq-Clients stecken in `SttTranscriber`/`LlmPolisher` —, Einfüge-Politik
über opake Fenster-Token, Lieferung genau einmal beim Abschluss mit
Rohtext-Rückfall bei Politurfehler, Wiederaufnahme offener Diktate); 17
Tests in `tests/fastpath.rs` mit Fakes — Wayland und X11 sind zwei
Fähigkeitensätze, keine Plattformweichen. Seit #14 (2026-12-02) steht die
erste Plattformschale: `apps/desktop` (Tauri 2/WebKitGTK, App-ID
`at.priv.graf.Diktatwerkstatt`, Fenster startet versteckt, Single-Instance)
mit Fähigkeitserkennung + `--dry-run` (Session-Art, Portal, SNI-Host, Secret
Service, Gerät — loggen ohne Textinhalte), GTK-Zwischenablage (drei Ziele,
`text/html` als nacktes Fragment, Marker ist Hoffnung, E5), Tray/SNI mit
Icon je Zustand, Wayland-Hotkeys über das GlobalShortcuts-Portal
(`Registry.Register` vor `CreateSession` auf derselben Verbindung), X11-
Rückfallkanal (vier Grabs je Kombination, `Ctrl+Alt+F<n>` tabu,
`_NET_ACTIVE_WINDOW` nur erstes Item, XTEST fügt **ein** Strg+V), cpal-Audio
(Standardgerät pro Aufnahme neu, `Data::bytes()`, rubato-Kette auf 16 kHz
mono in den Worker des Kerns), Selbstregistrierung (E7, alle drei Pflichten)
und keyring (Secret Service, Dienst `diktatwerkstatt`, Account `$USER`); der
Engine-Arbeiter-Thread führt die Effekte aus, die Live-Abnahme (end-to-end-
Diktat auf echter Sitzung) steht aus — #14 bleibt offen. Seit #7 (2026-12-02)
lebt das Fenster: die Workbench — zwei editierbare Reiter, Prompt-Bibliothek
mit Auswahl und CRUD, „Prompt anwenden", FIFO-Liste, „Neues Diktat aus der
Zwischenablage", „Anhängen", Knopf „In die Zwischenablage", Zustandsleiste —
steht implementiert in `apps/desktop` (`workbench.rs` Logik hardwarefrei
getestet, `ipc.rs` Tauri-Marshalling, plain HTML/JS ohne Build-Step); der
Liefer-Auslöser ist entschieden: **Reiterwechsel, Diktatwechsel in der
FIFO-Liste, Fensterschließen** (Fokusverlust verworfen, `DECISIONS.md`
2026-12-02). Die Live-Abnahme steht aus — #7 bleibt offen (Muster wie #14).
Bis #14 entstand Produktcode **nur hardwarefrei** — Domäne (#4), DSP-Port (#5), Konverter
(#10), STT-/LLM-Client (#6) und Fast Path (#8, alle erledigt) —, seit #14
steht die Linux-Schale auf den belegten Spike-Befunden;
Reihenfolge: Provisioning (#19, erledigt), Linux-Spike (#12, X11-Teil
gemessen, Wayland-Live-Befunde ausstehend),
Linux-Schale (#14, Implementierung steht, Live-Abnahme ausstehend),
Workbench (#7, Implementierung steht, Live-Abnahme ausstehend),
Linux-Paketierung (#17: AppImage-Teil steht seit 2026-12-02 —
`scripts/build-appimage.sh`, Artefakt in `~/Applications/diktatwerkstatt/`,
Live-Abnahme ausstehend, `.deb` bewusst noch offen),
macOS-Spike (#13), Windows-Spike (#1, erledigt).
Das Grill-Ergebnis steht als Kommentar an Epic #3 und ist in `CONTEXT.md`,
`DOMAIN.md` und `DECISIONS.md` eingearbeitet; die Beschlusslage vom 2026-11-16
(drei Ziele, kein Tastenhook, Fähigkeitsleiter) in `docs/ai/DECISIONS.md`, E1–E10.

## Stack

- **Rust** für Kern und Plattformnähe: Audio (`cpal`), globale Hotkeys (kein
  Hook), Zwischenablage (eigene Plattformmodule; `arboard` kann weder
  Privatformate noch den `CF_HTML`-Umschlag), Tray (`tray-icon`), Win32
  (`windows`).
- **Tauri mit drei Webviews** für die Workbench — WebView2 (Windows), WebKitGTK
  (Linux), WKWebView (macOS) —, mit `windows: []` als Startzustand. Der Kern
  läuft ohne jede Webview.
- **SQLite** über `rusqlite` (gebündelt). Kein ORM.

## Aufbau

```
crates/core/        Domäne. Keine UI-, keine Plattform-Abhängigkeit, kein
                    cfg(target_os), kein enum Platform.
apps/desktop/       Tauri-App: Tray, Hotkeys, Zwischenablage, Fenster — je Ziel
                    eine dünne Schale um denselben Kern.
```

`crates/core` muss ohne laufende App und auf jedem Ziel testbar sein. Was eine
Plattform kann, meldet die Schale beim Start als **Fähigkeitsleiter**
(`docs/ai/DOMAIN.md`); der Kern leitet sein Verhalten daraus ab. Wer eine
Abhängigkeit nach `core` zieht, die nur auf einer Plattform kompiliert, oder
dort `cfg(target_os)` schreibt, hat die Schichtung gebrochen.

## Verifikation vor jedem Commit

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Nur grün wird committet. Keine Ausnahmen.

Seit #4 existiert das Crate: die drei Befehle laufen im Workspace-Wurzelverzeichnis
und decken den Kern ab (seit #7: 224 Tests und ein Doctest — 17 Invarianten, 26
DSP, 28 Naht, 19 Fragmentierung, 22 Lieferung, 31 STT/LLM gegen den lokalen
Mock, 17 Fast Path gegen Fakes; seit #14 zusätzlich 64 Schalen-Tests in
`apps/desktop` — 41 Schale, 21 Workbench-Logik aus #7 mit temp-Store und
Fake-Politur, 2 mitwachsender Transkriber —, alle ohne Display, Portal,
Audio-Gerät und Netz). Ein Test
zählt nur, wenn er die zugehörige
Aussage wirklich bricht — der
Nachweis steht in den Commits zu #4
(drei Invarianten einzeln entfernt, drei Tests rot), zu #5 (Suchfenster ignoriert
⇒ vier Tests rot; Q-Gate auf „immer" ⇒ drei Tests rot), zu #10 (geordnete
Liste als `<ol>` ⇒ zwei Tests rot; kursiv durchgereicht ⇒ einer; kein
`&`-Escaping ⇒ einer), zu #6 (Prompt-Fallback entfernt ⇒ einer rot;
`trim_echo` aus der Naht-Verdrahtung entfernt ⇒ einer rot;
`words[]`-Rekonstruktion durch das `text`-Feld ersetzt ⇒ einer rot, sieben
Mitzeuginnen rot), zu #8 (Degradation `same_window → never` entfernt ⇒
Wayland-Degradations-Test rot; Rohtext-Rückfall bei Politurfehler entfernt ⇒
Rückfall-Test rot; `WriteClipboard` vorzeitig beim Stopp ⇒
„Zwischenablage unberührt"-Assertion rot; Wiederaufnahme-Abschluss entfernt ⇒
Resümee-Test rot) und zu #7 (Verlassen-Lieferung entfernt ⇒
Verlassen-Test rot; `deliver`-Validierung beim polierten Kopierknopf
umgangen ⇒ Kopierknopf-Test rot; Prompt-Löschen ohne Auswahl-Aufräum ⇒
Lösch-Test rot, weil die Engine mit dem Geistertext weiterpoliturierte).

Die Konsistenzprüfung der Dokumente bleibt daneben bestehen: `CONTEXT.md` ist die
Quelle der Begriffe, `DOMAIN.md` die Quelle der Invarianten, `DECISIONS.md` darf
keine dazu widersprüchliche Entscheidung enthalten. Ein Doku-Commit ist grün, wenn
keine Vokabel und keine Invariante an zwei Stellen verschieden definiert ist.

Die Toolchain ist nicht überall vorhanden. **#19 hat claw provisioniert**
(2026-11-20): rustc/cargo 1.100.0 mit `clippy` und `rustfmt`,
`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `librsvg2-dev`,
`libayatana-appindicator3-dev`, `patchelf`, `libfuse2t64`, `libasound2-dev`,
`appimagetool`; die drei Befehle oben laufen dort grün. Zwei Fallen dabei (Details
in `docs/ai/PITFALLS.md`): `--profile minimal` bringt **weder `clippy` noch
`rustfmt`**, und `ssh claw 'cargo …'` findet `cargo` nicht, weil sshd eine
Non-Login-Shell startet.

**elite hat seit 2026-11-21 ebenfalls cargo 1.100.0 mit `clippy`/`rustfmt`**
(#12, Spike-Prüfstand X11) — ohne `libwebkit2gtk-4.1-dev`/`libgtk-3-dev`, taugt
also für Kern und Spikes, nicht für Tauri-Schalen.

**think ist seit 2026-11-21 der Kern-Bauplatz** (#20): cargo 1.100.0 mit
`clippy`/`rustfmt` und `libasound2-dev`, 4 Kerne und 30 GB RAM. Seit dem
AppImage-Bau (#17, 2026-12-02) stehen dort auch die Tauri-`-dev`-Pakete
(`libwebkit2gtk-4.1-dev` 2.52.6, `libgtk-3-dev`, `librsvg2-dev`,
`libayatana-appindicator3-dev`) sowie `patchelf`, `libfuse2t64`,
`appimagetool` und linuxdeploy in `~/.local/bin` — Schale, Kern **und**
AppImage werden seither auf think gebaut; claw bleibt der zweite
baufähige Host.

## Commits und Issues

- Conventional Commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`), auf
  Deutsch oder Englisch, aber innerhalb eines Commits einheitlich.
- Jede Commit-Message referenziert das Issue mit `#<Nummer>`.
- Trunk-basiert auf `main`, keine Feature-Branches ohne Grund.

## gh-Konventionen

- Immer `gh issue view <N> --json title,body,comments` — **nie** das nackte
  `gh issue view`. Die nackte Form scheitert in diesem Repository an der
  Projects-classic-Abstimmung (belegt am 2026-11-16).
- Für alle lesenden `gh`-Befehle `--json` mit expliziten Feldern verwenden; das
  vermeidet Deprecation-Warnungen und hält die Ausgabe schlank.

## Daten und Geheimnisse

- API-Schlüssel nie in der Datenbank, nie im Repository. Windows Credential
  Manager, unter Linux der Secret-Service, unter macOS der Schlüsselbund.
- Diktate sind Mandantendaten. Keine Telemetrie, keine Protokolle mit
  Textinhalten, keine Cloud außer der ausdrücklich konfigurierten STT-/LLM-API.
- Beim Schreiben in die **Systemzwischenablage** die History-/Cloud-Ausschlussformate
  setzen, soweit die Plattform sie kennt (siehe `docs/ai/DOMAIN.md`, „Formate und
  Ausschluss je Plattform") — **auch beim Knopf „In die Zwischenablage"**. Der
  Knopf ist kein bewusstes „Transkript kopieren": die Quelle des Textes ist
  dieselbe wie bei der Automatik, ein Mandantendiktat gehört nicht in `Win+V`.
  Unter Windows sind die Marker erzwungen (`CanIncludeInClipboardHistory=0`,
  `CanUploadToCloudClipboard=0`, `ExcludeClipboardContentFromMonitorProcessing`);
  macOS kennt die De-facto-Konvention `org.nspasteboard.ConcealedType`; unter
  Linux gibt es praktisch nichts (KDE: `x-kde-passwordManagerHint`; gemessen am
  2026-11-21: `xfce4-clipman` ignoriert den Hinweis) — dort wird **nicht**
  behauptet, dass nichts in einer History landet. Eine bewusste Aktion
  „Transkript kopieren" gibt es derzeit nicht; sobald es sie gibt, gilt der
  Ausschluss für sie **nicht** — sonst ist der Text nach dem Kopieren nicht in
  der History des Nutzers (siehe `docs/ai/INTEGRATION.md`).

## Dokumentation

- `docs/ai/` ist ein **OKF-v0.2-Bundle**, nicht nur ein Verzeichnis mit
  Markdown. Jede Konzeptdatei trägt das Envelope:

  ```yaml
  ---
  type: <Konzepttyp>
  title: <Titel>
  description: <eine Zeile>
  tags: [<tag>, ...]
  generated: { by: <producer>/<version>, at: <ISO-8601-UTC> }
  status: stable        # draft | stable | deprecated — sonst nichts
  sources:              # wenn eine Aussage auf externe Quellen zurückgeht
    - id: <kurzschlüssel>
      resource: <URL oder Pfad>
      title: <Kurzbezeichnung>
  ---
  ```

  `status` kennt nur `draft`, `stable`, `deprecated` — `active` ist kein
  OKF-Wert. `generated.by` folgt der Actor-Konvention `<producer>/<version>`
  (Menschen: `human:<id>`). Behauptungen mit Zahlen oder Zitaten bekommen eine
  Fußnote, deren Label die `sources[].id` ist; die Belege stehen im
  Frontmatter, nicht im Fließtext.
- `docs/ai/index.md` trägt `okf_version: "0.2"` und wird bei jeder neuen oder
  entfernten Konzeptdatei mitgezogen. `docs/ai/log.md` bekommt bei jeder
  Änderung einen datumsgruppierten Eintrag (neueste oben).
- `index.md` und `log.md` sind reservierte Dateinamen und dürfen nicht als
  Konzeptdatei verwendet werden.
- `CONTEXT.md` liegt bewusst außerhalb des Bundles (es ist das Glossar des
  ganzen Repositories) und trägt trotzdem ein Envelope.
- Neue Begriffe gehören in `CONTEXT.md`, neue Regeln in `docs/ai/DOMAIN.md`,
  neue Entscheidungen nach `docs/ai/DECISIONS.md` — mit verworfener Alternative.
- Beobachtungen, die diesen Dokumenten widersprechen, werden im selben Commit
  korrigiert.

## Repository und Kontakt

- GitHub: `georgernstgraf/diktatwerkstatt`
- Issues: GitHub Issues; Epic #3 mit den Sub-Issues #1, #4–#19 (#1, #2, #4,
  #5, #6, #8, #10, #11 und #19 geschlossen; #20 Provisioning ebenfalls).
  Reihenfolge: #19 Provisioning → #12 Linux-Spike → #13 macOS-Spike → #1
  Windows-Spike; nach dem Provisioning hardwarefrei parallel dazu #4/#5/#10.
- Eigentümer: Georg Graf <grafg@spengergasse.at>

## Sprache

Deutsch für Dokumentation, Begriffe und Commit-Texte. Englisch nur für
Bezeichner im Code.
