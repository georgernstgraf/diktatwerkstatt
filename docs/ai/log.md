# Persistenz-Log

## 2026-12-02 — Live-Testanleitung und API-Schluessel-Weg (#14)

* **Erledigt**: `--set-key` legt den API-Schluessel aus einer stdin-Zeile in
  den Secret Service (Dienst `diktatwerkstatt`, STT und LLM lesen denselben;
  nie als Argument, nie in einer Datei); leerer Schluessel ist ein Fehler mit
  Handlungsanweisung. Gegenprobe: Trim entfernt ⇒ zwei Schalen-Tests rot.
* **Erledigt**: [`TESTANLEITUNG.md`](../TESTANLEITUNG.md) im Repo-Root ist die
  Live-Abnahme der offenen Issues #7/#14/#17 (und der offenen Wayland-Fragen
  von #12): Startwege (AppImage → Selbstregistrierung → Start aus der
  GNOME-Übersicht wegen des cgroup-Gates), Erst-Einwilligung, end-to-end-
  Diktat roh und poliert, Workbench, Neustart-Bindung, Wiederaufnahme — plus
  die Liste der zu notierenden Befunde.
* **Drift korrigiert**: `AGENTS.md` nannte #12 „erledigt", solange das Issue
  offen ist (Wayland-Live-Befunde ausstehend) — zurück auf „X11-Teil gemessen,
  ausstehend". `HANDOFF.md` Stand- und Nächster-Schritt-Block auf den
  One-Shot-Stand (Live-Abnahme nach TESTANLEITUNG, vertagte Reste: `.deb`,
  Prompt-Seed, Key-UI, AppStream).

## 2026-12-02 — AppImage: linuxdeploy-Route, Buildskript, Startanleitung (#17)

* **Erledigt**: das AppImage der Diktatwerkstatt steht — der
  AppImage-Teil von #17. `scripts/build-appimage.sh` baut von Grund auf
  wiederholbar: Release-Build der Schale (mit Frische-Bedingung — ist irgendeine
  Quelle neuer als das Binary, bricht der Lauf ab, statt ein altes Binary zu
  packen), AppDir mit zeichengenauer E8-Desktop-Datei
  (`at.priv.graf.Diktatwerkstatt.desktop`, App-ID aus `app_id.rs` gelesen, nicht
  hartkodiert) und 128er-Icon, Bündelung über linuxdeploy mit dem GTK-Plugin
  (WebKitGTK, JavaScriptCore, Soup, GStreamer-Basis, GTK-Stack, gdk-pixbuf-
  Loader, immodules, printbackends — die Datei wird groß, E7 akzeptiert),
  Auslieferung nach
  `~/Applications/diktatwerkstatt/Diktatwerkstatt-0.1.0-x86_64.AppImage`
  (86 MB, sha256 0004205b90c962b76b198fb33be0f41388ae0edfc923aa096618f44dddbe3db4),
  nicht committet. Danach prüft das Skript dreifach: AppDir (E8), AppImage-
  Extrakt und `--dry-run` aus dem AppImage gegen das nackte Binary
  (Fähigkeitssatz byte-gleich); `--pruefen <AppDir>` ist der Gegenproben-Modus.
* **AppIndicator-Ausschluss (E7)**: die Tray-Bibliothek
  `libayatana-appindicator3` wird von `libappindicator-sys` 0.9.0 (via
  `tray-icon`) **erst zur Laufzeit gedlopen't** — kein `NEEDED`-Eintrag, also
  Host-Bibliothek erzwungen und für linuxdeploy unsichtbar;
  `--exclude-library 'libayatana-*'` bleibt als doppelte Absicherung im Skript.
* **Gegenproben**: (a) falsch benannte Desktop-Datei im AppDir ⇒
  Prüfschritt rot („Desktop-Datei fehlt oder heißt nicht zeichengenau E8"),
  ebenso falsches `Icon=`; (b) Baustschritt auskommentiert + Quelle angerührt ⇒
  klarer Abbruch („Release-Binary ist älter als die Quellen … — erst neu
  bauen") statt altes Binary zu packen.
* **Befunde** (alles in `PITFALLS.md`, „AppImage-Bau"): das GTK-Plugin hat
  keine Release-Assets (404) — es ist ein Shellskript auf master; das
  Ausgabe-Plugin schreibt ins CWD (`LDAI_OUTPUT`, kein `*_DIR`); der generierte
  AppRun-Hook erzwingt `GTK_THEME=Adwaita:light|dark` und `GDK_BACKEND=x11`
  (unter Wayland läuft das Fenster also über XWayland — Live-Prüfpunkt,
  dokumentiert, nicht geflickt); `Categories=Office;TextTools;` statt zweier
  Hauptkategorien; appimagetool lädt den Typ-2-Runtime beim Packen aus dem
  Netz; `libasound.so.2` ist auf der linuxdeploy-Blacklist (Audio läuft über
  die Host-ALSA).
* **Offen**: Live-Abnahme (echte Sitzung), `.deb` (bewusst vertagt),
  AppStream-Metadaten (optional), `StartupWMClass=diktatwerkstatt` per
  `xprop` nachweisen.

## 2026-12-02 — Workbench: Reiter, Prompts, FIFO, Lieferknopf, Liefer-Auslöser (#7)

* **Erledigt**: die Workbench steht — das Fenster hat Leben (#7).
  Kern minimal erweitert: `Store::begin_dictation_from_text` (Diktat aus
  der Zwischenablage, abgeschlossen geboren — `audio_dir = NULL` — mit
  FIFO-Räumung wie `begin_dictation`; die Räumung ist in
  `evict_beyond_fifo` ausgemeißelt). Die Schale: `workbench.rs` hält die
  Fenster-Befehle als reine Logik gegen Engine/Store (Start, Diktat
  lesen, Rohtext korrigieren, Poliert setzen, **Ansicht verlassen**,
  **sichtbaren Reiter kopieren**, neues Diktat aus der Zwischenablage,
  Anhängen, **Prompt anwenden**, Prompt-CRUD, Auswahl setzen) mit
  Fehlercodes fürs Fenster; `ipc.rs` ist die dünne Tauri-Marshalling-
  Schicht (`spawn_blocking`-Antworten, GTK-Clipboard-Lesen auf dem
  Haupt-Thread); `ShellEvent::Ui` trägt die Befehle zum Arbeiter-Thread,
  der sie ausführt und die Effekte (`WriteClipboard` — Einfügen entsteht
  daraus nie) wie die des Kerns ausführt. „Prompt anwenden" läuft über
  eine eigene `LlmPolisher`-Instanz der Schale — keine neue Kern-API;
  die Prompt-Auswahl hält IDs, betankt die Engine frisch und räumt beim
  Löschen/Artwechsel auf. Der `MeldenderTranskriber` meldet jede fertige
  Fragment-Transkription: der Rohtext-Reiter wächst mit, auch bei
  verborgenem Fenster; Events `workbench:zustand/fragment/aufnahme/
  fertig/fehler/schliessen` ans Frontend (Tauri-ACL über
  `AppManifest::commands` + `capabilities/default.json`,
  `withGlobalTauri`, kein Build-Step).
* **Beschluss**: der Liefer-Auslöser ist das **Verlassen** — Reiterwechsel,
  Diktatwechsel in der FIFO-Liste, Fensterschließen (Fokusverlust und
  reiner Knopfzwang verworfen); `DECISIONS.md` 2026-12-02, `DOMAIN.md`
  nachgezogen, `CONTEXT.md` hat den Begriff **Verlassen**.
* **Abnahme**: alle automatisierbaren Kriterien grün — 17 Invarianten
  (dazu zwei neue: Diktat aus der Zwischenablage abgeschlossen geboren
  und FIFO-treu) und 64 Schalen-Tests (21 Workbench-Logik mit temp-Store
  + Fake-Politur, 2 mitwachsender Transkriber). „Prompt anwenden"
  schreibt `polished_text` UND liefert (Effekt-Protokoll) UND fügt nie
  ein; unlieferbare Politur (Tabelle) bleibt ohne Slot, ohne Effekt, mit
  typisiertem Fehler; Rohtext-Korrektur verwirft das Polierte sichtbar;
  Anhängen auf offener Transkription verweigert mit `TranscriptionOpen`;
  das Diktat aus der Zwischenablage endet abgeschlossen ohne `audio_dir`;
  Kopierknopf: Roh als maskiertes `<p>` ohne `deliver`, Poliert über
  `deliver` mit typisiertem Fehler. Gegenproben: Verlassen-Lieferung
  entfernt ⇒ ein Test rot; `deliver`-Validierung umgangen ⇒ ein Test
  rot; Prompt-Löschen ohne Auswahl-Aufräum ⇒ ein Test rot. Die
  Live-Abnahme (Fenster unter 600 ms aus dem Tray, Reiter-Verhalten,
  Mitwachsen) gehört in den Nutzertest — **#7 bleibt offen** (Muster
  wie #14).
* **Update**: [STATE.md](STATE.md) (auch #14-Drift nachgezogen),
  [HANDOFF.md](HANDOFF.md) (Auslöser entschieden, Stand),
  `AGENTS.md` (Status und Testzahlen: 224 Tests + 1 Doctest).

## 2026-12-02 — Fast Path im Kern: Zustände, Lieferung, Einfüge-Politik, Fähigkeits-Schnittstelle (#8)

* **Erledigt**: der Fast Path steht in `crates/core` — `capabilities.rs`
  (die Fähigkeitsleiter als Datentypen, `Capabilities` von
  `global_hotkey` bis `audio_host`, Degradationsregel zur sicheren Seite)
  und `engine.rs`: Zustände `IDLE, RECORDING, PAUSED, TRANSCRIBING,
  POLISHING, READY, POLISHED, FEHLER` (ein Fehlerzustand), Ereignisse
  (Diktier-Hotkeys als Umschalter — während einer Aufnahme beenden beide,
  das Moduspaar wird beim Start entschieden; Pause/Fortsetzen nur in
  Aufnahme/Pause; `AudioComplete` als Vertrag der Schale, dass nach dem
  Stopp kein Fragment mehr kommt), Effekte als Daten (`Effect`), eine
  **reine** Zustandsmaschine ohne jedes I/O. Die `Engine` orchestriert
  `Store` und die neuen Traits `Transcribe`/`Polish` (Adapter für die
  ureq-Clients: `SttTranscriber` hält das Vorfragment im Speicher,
  `LlmPolisher` reicht die Prompt-Auswahl je Aufruf durch). Lieferung
  genau einmal beim Abschluss: Rohtext als einzelnes maskiertes `<p>`
  (bewusst nicht durch `deliver()` — er ist kein Markdown, Invariante 10),
  poliert über `deliver()` mit typisiertem Fehler statt Reparatur,
  Rohtext-Rückfall bei Politur- oder Lieferfehler, Stille liefert
  nichts. Einfüge-Politik `insert_after_dictation` über opake
  `WindowToken`: Degradation (`same_window` ohne `foreground_window` ⇒
  `never`), nie ins eigene Fenster auch bei `always`, höchstens ein
  Einfügen pro Abschluss, nie bei „Prompt anwenden". Wiederaufnahme über
  `Store::open_dictations`/`resume` (Naht kahl, fügt nie ein).
  `Error::PromptChoiceMissing` verweigert „diktieren poliert" ohne
  Prompt-Auswahl. Die Abnahmekriterien von #8 sind vorab auf die
  Beschlusslage E2/E3 zurückgesetzt worden (Kommentar an #8): Hook,
  „Space schlucken" und `Win+V` sind gegenstandslos.
* **Abnahme**: alle automatisierbaren Kriterien grün — 17 Tests in
  `crates/core/tests/fastpath.rs` mit Fakes (kein Fenster, kein Netz,
  kein Tray): volles Diktat ohne jedes Fenster mit genau einem
  `WriteClipboard` und richtiger Payload, Zwischenablage vorher
  unberührt, Wayland-Fake fügt nie ein, X11-Fake nur beim selben
  Fenster-Token, eigenes Fenster nie auch bei `always`,
  Politurfehler/Unlieferbarkeit ⇒ Rohtext-Rückfall, Stille ohne
  Lieferung, Wiederaufnahme mit und ohne Verzeichnis, Rohtext-Edit
  verwirft das Polierte. Gegenproben: Degradation entfernt ⇒
  Wayland-Degradations-Test rot; Rohtext-Rückfall entfernt ⇒
  Rückfall-Test rot; `WriteClipboard` vorzeitig beim Stopp ⇒
  „Zwischenablage unberührt"-Assertion rot; Wiederaufnahme-Abschluss
  entfernt ⇒ Resümee-Test rot. Die hardwarenahe Ausführung (echtes Tray,
  echte Hotkeys, echte Zwischenablage) ist Sache der Schalen #14/#15/#16;
  der End-to-End-Nachweis folgt dem Nutzertest.
* **Update**: [STATE.md](STATE.md), `AGENTS.md` (Status und Testzahlen:
  158 Tests + 1 Doctest).

## 2026-12-02 — STT- und LLM-Client im Kern (#6)

* **Erledigt**: die OpenAI-kompatiblen Clients stehen in `crates/core` —
  `stt.rs` (`POST /audio/transcriptions`, `verbose_json`, Text aus `words[]`,
  Retry-Leiter 3/1 s/2 s nur bei Netz/5xx/429, 400-Fallbacks: erst `prompt`
  samt Abschaltung für die Sitzung, dann `timestamp_granularities`),
  `transcribe_fragment` mit Naht-Verdrahtung (nur bei konditionierter Naht:
  `upload`-Pre-roll aus dem Speicher, `prompt` ≤ 96 Zeichen, danach
  `trim_echo` ≤ 8 Token) und exponentiellem Backoff bis Erfolg, Obergrenze
  als typisierter Fehler, `.wav` bleibt liegen; `llm.rs` (`POST
  /chat/completions`, **ein** Aufruf über das ganze Transkript,
  `finish_reason=length` und `context_length_exceeded` als typisierte
  Fehler, nie kürzen); `providers.rs` (Presets als Daten); `secrets.rs`
  (`SecretStore`-Trait, Implementierung gehört der Schale #14).
  HTTP synchron über `ureq` (rustls, multipart, json), Timeouts 30 s STT /
  120 s LLM, Backoffs per Konfiguration abschaltbar.
* **Abnahme**: alle automatisierbaren Kriterien grün — 31 Tests in
  `crates/core/tests/stt_llm.rs` gegen einen lokalen Mock auf 127.0.0.1
  (kein echtes Netz): 400-mit-Prompt, 429, Timeout, leerer/fehlender
  `words[]`, überschrittene Modellkapazität (~20 000 Token ⇒ typisierter
  Fehler, ein Aufruf), fehlender Schlüssel ohne Panic, `/models`,
  Naht-Verdrahtung, Fragment-Obergrenze. Gegenproben: Prompt-Fallback
  entfernt ⇒ ein Test rot; `trim_echo` entfernt ⇒ ein Test rot;
  `words[]`-Rekonstruktion durch das `text`-Feld ersetzt ⇒ ein Test rot
  (sieben Mitzeuginnen). Der echte Cloud-Test (Whisper-Server und
  Cloud-Endpunkt) bleibt dem End-to-End-Nutzertest vorbehalten.
* **Update**: [STATE.md](STATE.md), `AGENTS.md` (Status und Testzahlen).

## 2026-11-26 — Windows-Spike abgeschlossen (#1)

* **Erledigt**: der letzte offene Punkt von #1 ist belegt — der Linux-Build des
  Wegwerf-Crates kompiliert auf **think** (cargo 1.100.0). Voraussetzung war die
  Zerlegung: Windows-Teile in ein Modul hinter `#[cfg(windows)]`, die
  `windows`-Abhängigkeit unter `[target.'cfg(windows)'.dependencies]`. Das
  Linux-Binary läuft als No-Op (Exit 0); `cargo build` und
  `cargo clippy --all-targets` sind grün (nur die erwartete Warnung
  „unused dependency `cpal`" — auf Linux liegt der Audio-Code im gegateten
  Modul). Befund in [PITFALLS.md](PITFALLS.md), Abschnitt „Windows".
* **Entscheidung**: die VM-Gegenprobe auf think **entfällt** — die Messungen
  liefen auf echtem Windows 11 mit echter Hardware (Realtek-Audio,
  USB-Headset-Wechsel, Word 365 Build 20625); das ist die strengere Probe.
  Die Schale (#16) nimmt die `cfg`-Trennung von Anfang an vor.
* **Abnahme**: alle Bausteine von #1 sind belegt (Zwischenablage samt
  Win+V-Ausschluss, Hotkeys ohne Hook, Tray, Textinjektion, Audio 30 s,
  Gerätewechsel negativ-aber-sauber, Word „Merge Formatting"); Issue #1
  geschlossen. Sichtprüfungen (Tray-Symbol, Einfügen mit Blick auf den
  Bildschirm) bleiben Sache der Schalen (#12/#14, #16) mit entsperrter Sitzung.
* **Update**: [HANDOFF.md](HANDOFF.md) (Schritt 4c → erledigt),
  [STATE.md](STATE.md), [PITFALLS.md](PITFALLS.md).

## 2026-11-21 — Konverter: constrained Markdown → Fragment und Reintext (#10)

* **Creation**: `crates/core/src/delivery.rs` mit `deliver(markdown) ->
  Delivery { html, text }`, `Delivery`, `DeliveryError` und `Construct`, dazu
  `Error::Delivery` (`From<DeliveryError>`), damit Aufrufer `?` schreiben.
  `tests/lieferung.rs` (22 Tests): die neun Fälle aus #10 (Umlaute byte-gleich,
  `h1`–`h6`, `ul`/`li`, `strong`, geordnete Liste als Text mit Ziffern,
  typisierte Fehler, leere Nutzlast, kein abschließender Umbruch, kein
  `CF_HTML`-Umschlag) und die Grenzen des Parsers.
* **Entscheidung**: ein `\n` zwischen Blöcken (keine Leerzeile), jeder
  Rubrum-Punkt ein eigener `<p>` mit seinem Marker, kein `<ol>` — siehe
  [DECISIONS.md](DECISIONS.md) vom 2026-11-21.
* **Verifikation**: `cargo fmt --check`, `cargo clippy --all-targets -- -D
  warnings`, `cargo test` grün auf **think** (Rust 1.100.0): 110 Tests plus ein
  Doctest, ohne Hardware und ohne Netz.
* **Gegenprobe**: geordnete Liste als `<ol>` ⇒ zwei Lieferungstests rot;
  kursiv durchgereicht ⇒ ein Test rot; kein `&`-Escaping ⇒ ein Test rot.
* **Update**: [DOMAIN.md](DOMAIN.md) („Was `deliver` genau ausgibt"),
  [STATE.md](STATE.md) (Artefakt, 110 Tests, nächster Schritt #6),
  [HANDOFF.md](HANDOFF.md) (Schritt 5c), `index.md`, `AGENTS.md`.

## 2026-11-21 — DSP-Port: Stillemaß, Naht und Fragmentierung in Rust (#5)

* **Creation**: `crates/core/src/audio/` mit `pcm.rs` (Hochpass 80 Hz mit
  `i16`-Quantisierung, Rahmenpegel, Upload-Konditionierung, WAV-Schreiber und
  -Leser), `silence.rs` (Q über der Achse `0,65·M + 100`, Flächenzentroid,
  Randklemmung, Zwangsschnitt am leisesten Rahmen), `seam.rs` (Q-Gate,
  Pre-roll, Prompt-Carry-over ≤ 96 Zeichen, Echo-Trim ≤ 8 Token,
  Token-Überlappung) und `fragmenter.rs` (Slice 21 s, Suchfenster 6,3 s,
  Spool, genau eine `NNN.wav` je Fragment, Worker über `mpsc`).
  Drei neue Testdateien: `tests/audio.rs` (26), `tests/naht.rs` (28),
  `tests/fragmentierung.rs` (19); zusammen 88 Tests mit den Invarianten.
* **Entscheidung**: Slice-Modell statt Vorwärtsfenster, Pre-roll im Speicher
  statt als Seitendatei, Q-Gate als Produktionsdefault, PCM als `&[i16]` —
  siehe [DECISIONS.md](DECISIONS.md) vom 2026-11-21.
* **Verifikation**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`
  und `cargo test` grün auf **think** (Rust 1.100.0), ohne Hardware und ohne
  Netz. Die exakten Schnittwerte der Kotlin-Referenz (7280, 5680, 7280, 400,
  80, 240, 9200 Samples) sind reproduziert.
* **Gegenprobe**: Suchfenster ignoriert ⇒ vier Fragmentierungstests rot;
  Q-Gate auf „immer" ⇒ drei Nahttests rot. Die Tests hängen an der Aussage,
  nicht an der Implementierung.
* **Update**: [DOMAIN.md](DOMAIN.md) (neuer Abschnitt „Audio: Slice, Stillemaß
  und Naht", Ablauf roh), [STATE.md](STATE.md) (Artefakte, 88 Tests, nächster
  Schritt #10), [HANDOFF.md](HANDOFF.md) (Schritt 5b, offener Zwischenraum an
  der Naht für #6), `CONTEXT.md` (Slice, Suchfenster, Pre-roll im Speicher),
  `index.md`, `AGENTS.md`.

## 2026-11-21 — Domänenkern gebaut: zwei Tabellen, Arbeitsverzeichnis, FIFO, zehn Invarianten (#4)

* **Creation**: `Cargo.toml` (Workspace, Edition 2024, `rust-version` 1.89 wegen
  `rusqlite` 0.43) und `crates/core` mit `error.rs` (typisierte Fehler, kein
  Panic an Aufruferfehlern), `fragments.rs` (`WorkingDir`: `NNN.wav`/`NNN.txt`,
  Schreiben über `.tmp` + `rename`), `store.rs` (zwei `STRICT`-Tabellen,
  `PRAGMA user_version = 1`, WAL mit `synchronous = FULL`) und
  `tests/invarianten.rs` (15 Tests, einer je Invariante plus die Fälle aus dem
  Issue).
* **Entscheidung**: der Abschluss ist im Code zweistufig (`commit_raw_text`,
  dann `remove_working_dir`), `finish_transcription` ist der Weg der App — siehe
  [DECISIONS.md](DECISIONS.md) vom 2026-11-21. Weitergegeben werden `Diktat` und
  `WorkingDir`; der sichtbare Text hat genau einen Leseweg (`view_text`), damit
  Fenster und Zwischenablage nicht auseinanderlaufen können (Invariante 8).
* **Verifikation**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`
  und `cargo test` grün auf **think** (Rust 1.100.0, `rusqlite` 0.43 gebündelt,
  `tempfile` nur als Dev-Abhängigkeit) — ohne laufende App, ohne Netz nach dem
  ersten Bau.
* **Gegenprobe**: drei Invarianten einzeln aus dem Code entfernt —
  Append-Sperre, Lückenprüfung der Verkettung, Reihenfolge im Abschluss — und
  jedes Mal wurde genau der zugehörige Test rot. Die Tests hängen an der
  Invariante, nicht an der Implementierung.
* **Update**: [DOMAIN.md](DOMAIN.md) (Arbeitsverzeichnis: Nummerierung ab `001`,
  `.txt` gewinnt gegen `.wav`, fehlendes Verzeichnis bei gesetztem `audio_dir`),
  [PITFALLS.md](PITFALLS.md) (die Agent-Shell auf think findet `cargo` nicht im
  `PATH`), [STATE.md](STATE.md), [HANDOFF.md](HANDOFF.md), `AGENTS.md`, `README.md`.

## 2026-11-21 — think ist der Kern-Bauplatz: Rust 1.100.0 provisioniert (#20)

* **Messung**: rustup mit `--default-toolchain 1.100.0 --profile default` (enthält
  `clippy` 0.1.100 und `rustfmt` 1.11.0) plus `libasound2-dev`. Wegwerfcrate mit
  `rusqlite 0.43` (`bundled`) und `cpal 0.18.2`: `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings` und `cargo test` grün, der
  SQLite-Test liefert 42 — die beiden echten Kern-Abhängigkeiten bauen also.
  Tauri-`-dev`-Pakete wurden **nicht** installiert: think baut den Kern, claw die
  Schale.
* **Update**: [AGENTS.md](AGENTS.md) (Verifikationsabschnitt: think als
  Kern-Bauplatz, claw für Schalen), [STATE.md](STATE.md), [HANDOFF.md](HANDOFF.md)
  — die Aussage „think hat kein `cargo`" ist damit an allen drei Stellen
  ersetzt.
* **Nebenbefund**: das `rustup`-Installerskript gab beim Ausführen die
  Build-Ausgabe eines C-Crates auf stdout aus (auf elite und think gleich). Die
  Versionsprüfung danach (`cargo`, `clippy`, `fmt`) ist der verlässliche Beleg,
  nicht die Skriptausgabe.

## 2026-11-21 — Linux-Spike auf X11: Hotkeys, Injection, Zwischenablage, Tray, Audio (#12)

* **Messung**: Prüfstand elite (Xubuntu 26.04.1, XFCE 4.20.7, X11 `:0`), Rust
  1.100.0, `cpal` 0.18.2, Wegwerf-Crates außerhalb des Repos. **Hotkeys**:
  `XGrabKey` trägt (0,23–0,32 ms), Fremdbelegung meldet `BadAccess` (10/33);
  vier Masken je Kombination nötig, sonst stumm bei CapsLock; `Ctrl+Alt+F<n>`
  ist tabu, weil der Server es vor jedem Grab abfängt (XTEST schaltete real die
  VT um). **Injection**: XTEST mit Keysym-Remap byte-identisch (inkl. `😀`), aber
  nur mit ~25 ms Serialisierung (~32 Zeichen/s); ohne sie 81 von 200 Bytes
  verloren. `_NET_ACTIVE_WINDOW` hat zwei Items und tote IDs kommen vor.
  **Zwischenablage**: eigener Eigentümer mit sechs Zielen, HTML und Reintext
  byte-gleich; `xfce4-clipman` ignoriert `x-kde-passwordManagerHint` (gemessen
  mit Marker). **Tray**: nur StatusNotifier, kein XEmbed-Systray im Panel.
  **Audio 30 s**: +0,009 % / −0,024 % Frames, größte Lücke 12,3 ms, keine
  Streamfehler.
* **Umgebungsbefunde**: auf X11 gibt es das `GlobalShortcuts`-Portal **nicht**
  (21 Interfaces aufgezählt, Backend `-gtk`); `/tmp` auf elite ist tmpfs; der
  Alias `elite` zeigte auf eine tote VPN-Adresse (jetzt `10.8.0.3`).
* **Update**: [PITFALLS.md](PITFALLS.md) — neuer Abschnitt **X11**; [DOMAIN.md](DOMAIN.md)
  — gemessene Fähigkeitsmatrix Wayland/X11 plus vier Regeln; [INTEGRATION.md](INTEGRATION.md)
  — Hotkey-, Ziel-Fenster- und Zwischenablage-Zeile nachgezogen; [AGENTS.md](AGENTS.md)
  — Ausschluss-Hinweis und Toolchain-Lage (elite hat `cargo`); [STATE.md](STATE.md)
  und [HANDOFF.md](HANDOFF.md) auf den Stand gebracht.
* **Offen**: Wayland-Fragen 2 (Erst-Einwilligung über Neustart), 3 (Injection in
  Writer/Brave/GTK), 5/7 auf GNOME, Sichtprüfung des Tray-Symbols.

## 2026-11-21 — Audio, Gerätewechsel und Win+V-Ausschluss gemessen (#1)

* **Messung**: Audio über `cpal`/WASAPI auf dem Windows-Laptop, 48 kHz stereo F32 →
  16 kHz mono s16le: 30 s mit 1 453 920 statt 1 454 426 Frames (−0,035 %), 3 029
  Callbacks, größte Lücke 15,41 ms, Spitze −27,3 dBFS — **kein Aussetzer**.
  **Gerätewechsel**: USB-Headset während der Aufnahme → Stream invalidiert
  (`The stream configuration is no longer valid and must be rebuilt.`), Frames
  brechen nach 3,4 s von 30 s ab, Standardgerät flattert. Die Aufnahme überlebt
  den Wechsel **nicht**, sie endet mit meldbarem Fehler; ohne Behandlung endet sie
  still. **Win+V**: mit eingeschalteter History und `GetHistoryItemsAsync` geprüft —
  Text ohne Marker erscheint, Text mit Markern nicht.
* **Update**: [PITFALLS.md](PITFALLS.md) — Abschnitt Windows um `cpal`-Dauerlauf,
  Stream-Invalidierung beim Gerätewechsel und die belegte Marker-Wirkung ergänzt.
  [HANDOFF.md](HANDOFF.md) — #1-Tabelle auf „alles gemessen außer Linux-Build und
  VM-Gegenprobe".
* **Nebenbefund**: der Task Scheduler ließ den SYSTEM-Task in `Queued` hängen; der
  Weg in die Nutzersitzung war ein kurzlebiger Dienst unter `LocalSystem`
  (`CreateProcessAsUser` scheitert am fehlenden `SeTcbPrivilege` des Admin-Tokens).

## 2026-11-21 — Windows-Spike: Word, Hotkeys, Tray, Sitzungsgrenzen gemessen (#1)

* **Messung**: Wegwerf-Crate auf dem Windows-11-Laptop (`windows` 0.62.2),
  Word 365 Build 20625. Zwischenablage (`CF_HTML` mit Byte-Offsets, Umlaute,
  drei Marker) **grün**; Word macht aus `<h1>`/`<h2>` echte Formatvorlagen
  „Heading 1/2" und aus `<ul>` eine echte Aufzählung — die Grill-Sorge war
  unbegründet. `RegisterHotKey` global ohne Fenster: 3 von 3 ausgelöst
  (`gesendet=3 empfangen=3`), `Ctrl+Alt+F11/F12` fremdbelegt (1409). Tray über
  `Shell_NotifyIcon` inkl. `GetRect`-Beweis grün. `SendInput` mit
  `KEYEVENTF_UNICODE` tippt 32 Zeichen samt `äöüß` und Emoji zeichengleich.
  Zwischenablage-History war aus: Win+V-Ausschluss **nicht** gemessen.
* **Umgebungsbefunde**: die Zwischenablage ist **sitzungsgetrennt** (Session 0
  schreibt nicht in die Nutzersitzung); ohne **entsperrten** Desktop injiziert
  `SendInput` nichts (Winlogon hält den Eingabe-Desktop). Beides erklärt, warum
  die ersten Läufe 0 Events lieferten.
* **Update**: [PITFALLS.md](PITFALLS.md) — neuer Abschnitt **Windows**; die
  Aussage „Überschriften verflachen unter Merge Formatting" ist widerlegt und
  ersetzt. [HANDOFF.md](HANDOFF.md) — Abnahmekriterium beantwortet, #1-Stand als
  Tabelle, Umgebung um den Windows-Laptop und die Session-0-Regel ergänzt.
  [index.md](index.md) — Beschreibung nachgezogen.
* **Offen**: Audio (`cpal` 30 s, Gerätewechsel) und der Win+V-Ausschluss; beides
  braucht die VM auf think oder eine eingeschaltete History. #1 bleibt offen.

## 2026-11-20 — Provisioning auf claw erledigt (#19)

* **Erledigt**: claw ist provisioniert und verifiziert — rustc/cargo **1.100.0**,
  `clippy` und `rustfmt` nachgezogen (im Profil `minimal` nicht enthalten),
  Tauri-Abhängigkeiten und `libasound2-dev` per apt, `appimagetool` in
  `~/.local/bin`; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`
  und `cargo test` laufen dort grün, der cpal-Smoke-Build ebenso.
* **Update**: [HANDOFF.md](HANDOFF.md) — Schritt 3 auf „erledigt" mit
  Prüfstand-Tabelle und der Host-Regel, dass Linux-Messungen nicht vom
  Windows-Laptop aus laufen; neuer Abschnitt „In Arbeit — #12" mit dem ersten
  gemessenen Befund. [STATE.md](STATE.md) — claw provisioniert, #12 als nächster
  Schritt, Issue-Landschaft ohne #19. [PITFALLS.md](PITFALLS.md) — App-ID-Gate aus
  dem cgroup-Scope **gemessen** (statt „stumm"), `Registry.Register`, Laufzeit- vs.
  Entwicklungs-Paket bei ALSA, `--profile minimal`, Non-Login-PATH, 3-GB-RAM.
  [../../AGENTS.md](../../AGENTS.md) — Verifikationsabschnitt auf den Stand von #19.
* **Verworfen**: `--profile minimal` ohne `clippy`/`rustfmt`; `libfuse2` und
  `libasound2` unter den alten Namen suchen; Provisioning auch auf think/dell.

## 2026-11-20 — Reihenfolge bestätigt: Provisioning zuerst, dann Spikes und Kerne parallel (#19)

* **Update**: [HANDOFF.md](HANDOFF.md) — Schritt 5 beginnt nicht mehr „neben dem
  Provisioning", sondern **nach** #19 und läuft dann parallel zu den Spikes; die
  Reihenfolge selbst bleibt #19 → #12 → #13 → #1. Der Grund: ohne `cargo` gibt es
  keinen grünen Commit. [STATE.md](STATE.md) — der Abschnitt „Verifikation" sagte
  die Reihenfolge zweimal verschieden (einmal Kerne vor den Spikes, einmal
  parallel); jetzt einmal: #19 zuerst, danach #4/#5/#10 parallel zu
  #12 → #13 → #1. [../../AGENTS.md](../../AGENTS.md) — „hardwarefrei parallel
  #4/#5/#10" an beiden Stellen um „nach dem Provisioning" ergänzt.
* **Verworfen**: #4/#5/#10 schon während des Provisionings anfangen (kein
  `cargo`, also kein grüner Commit, den `AGENTS.md` verlangt); die Spikes hinter
  die Kerne schieben (dann bremsen die Hardware-Befunde den ganzen Strang).

## 2026-11-20 — Drei Ziele, Hook-freie Bedienung, Fähigkeitsleiter (#11)

* **Creation**: Beschlusslage E1–E10 des Eigentümers (2026-11-16) in die Doku
  eingearbeitet. Drei Ziele (Windows, Linux, macOS), ein Kern, drei dünne
  **Plattformschalen**; **kein globaler Tastenhook** — drei globale Hotkeys
  (diktieren roh, diktieren poliert, pausieren/fortsetzen), Space und Enter nur
  im **Diktierplatz**; **Fähigkeitsleiter** statt Plattformweichen im Kern;
  Zwischenablage-Ausschluss dreistufig; `Delivery { html, text }` trennt Fragment
  und `CF_HTML`-Umschlag; App-IDs `at.priv.graf.Diktatwerkstatt` (vorläufig);
  Name bleibt `diktatwerkstatt`.
* **Update**: [DECISIONS.md](DECISIONS.md) — zehn Einträge E1–E10 obenauf; die
  Einträge „Rust-Kern + Tauri/WebView2", „Einfügen ist eine Einstellung",
  „Semantisches HTML auf der Zwischenablage" und „Politur pro Diktat, über zwei
  Hotkeys" mit Amendierungsabsatz. [CONTEXT.md](../../CONTEXT.md) —
  **Plattformschale**, **Fähigkeitsleiter**, **Diktierplatz**, **Diktier-Hotkey**,
  **Pause-Hotkey** neu; **Zwischenablage** = Systemzwischenablage; Übergangstabelle
  `RECORDING→PAUSED` mit zwei Auslösern. [DOMAIN.md](DOMAIN.md) — „Lieferung"
  dreiteilig (gemeinsam / Windows / macOS und Linux) mit Ausschluss-Tabelle,
  „Ablauf: roh" Schritt 5 neu, neue Sektion **Fähigkeitsleiter**, Einfüge-Regel
  „nie ins eigene Fenster"; die zehn Invarianten unverändert.
  [PITFALLS.md](PITFALLS.md) — Hook-Passagen als „entfällt" markiert, neue
  Abschnitte **Linux und Wayland** und **macOS**. [INTEGRATION.md](INTEGRATION.md)
  — Linux- und macOS-Spalte, Korrektur Nr. 1 als „entfällt", `handy-keys` als
  Abgrenzung. [../../README.md](../../README.md) — „Windows-Hilfsprogramm" →
  drei Ziele, ein Kern. [../../AGENTS.md](../../AGENTS.md) — Stack „Tauri mit drei
  Webviews", Ausschlussregel mit Linux-Ausnahme, Status Doku-Phase, Issues
  #1/#4–#19. [HANDOFF.md](HANDOFF.md) und [STATE.md](STATE.md) — Reihenfolge
  Provisioning (#19) → Linux-Spike (#12) → macOS-Spike (#13) → Windows-Spike (#1).
  [index.md](index.md) — Beschreibungen nachgezogen.
* **Entfällt (markiert, nicht gelöscht)**: „Taste schlucken" via `WH_KEYBOARD_LL`
  und das eigene Modul (~300 Zeilen); „der Low-Level-Hook ist bei fokussierter
  Admin-App blind" samt „für Push-to-talk den Hook"; „Space darf nur im Zustand
  `RECORDING` geschluckt werden"; „Zwischenablage — die Windows-Zwischenablage";
  „Leertaste … wird nur in `RECORDING` geschluckt"; die offene Hotkey-Mechanik
  und Push-to-talk in `HANDOFF.md`; „WebView2" als Stackname.
* **Verworfen**: Windows-only; Windows+Linux ohne macOS; Electron; getrennte Apps
  je Plattform; Plattformweichen im Kern (`cfg(target_os)`, `enum Platform`,
  Feature-Flags); `WH_KEYBOARD_LL`; `evdev`/`/dev/input`; Hook nur unter Windows;
  Push-to-talk; `always` als Ersatz für fehlendes `foreground_window`; Ausschluss
  als „überall gelöst"; alles in einem `cf_html()`; nur `.deb` oder nur AppImage;
  Flatpak.
* **Offen**: Reihenfolge der Auslieferung (Architektur ja, Termin nein);
  App-ID endgültig mit der Namensfrage; Desktop-Auslöser von „verlassen" für die
  Bearbeiten-Lieferung; Windows-Installer (NSIS allein oder MSI zusätzlich).
* **Drift gebogen**: `AGENTS.md` verlangte `cargo fmt/clippy/test` vor jedem
  Commit, während auf claw weder `cargo` noch `rustup` existiert
  (Provisioning-Befund 2026-11-16). Die Toolchain-Lücke steht jetzt in
  `AGENTS.md` und `STATE.md` und ist #19 zugeordnet.
* **Verifikation**: zehn Prüfungen aus #11 — Doku-Diff, neue Begriffe in
  `CONTEXT.md`, „Windows-Zwischenablage", „geschluckt", `WH_KEYBOARD_LL`,
  `cfg(target_os)`, E1–E10, „Windows-only"-Reste, OKF-Envelopes, Log-Eintrag —
  alle grün.
* **Korrektur**: Issue-Landschaft in `AGENTS.md`, `STATE.md` und `HANDOFF.md`
  auf #1 und #4–#19 vervollständigt — die Plattformschalen #14–#16 und die
  Paketierung #17/#18 fehlten. Der Belegstatus der Linux-/macOS-Fallstricke ist
  in `index.md` und `STATE.md` präzisiert.
* **Abschluss**: Issue #11 geschlossen; #19 als Sub-Issue des Epics verlinkt,
  #3-Body auf die Drei-Ziele-Lage gezogen.
* **Korrektur**: #19 (Provisioning) gilt nur für **claw**; dell bleibt der
  Desktop-Prüfstand für echte Hotkeys und Tray, ohne Provisioning.

## 2026-11-19 — Kopier-Knopf als zweiter Weg

* **Creation**: Knopf **„In die Zwischenablage"** in der Workbench — liefert den
  sichtbaren Reiter jederzeit (ohne Bearbeitung, ohne Verlassen, ohne Einfügen),
  mit History-Ausschluss wie jede andere Lieferung. Dieselbe Regel im
  Polished-Editor (#166).
* **Update**: [DECISIONS.md](DECISIONS.md) — neuer Eintrag (24, „Kopier-Knopf als
  zweiter Weg"), 23 aus dem Eintrag darunter bleibt bestehen. [DOMAIN.md](DOMAIN.md)
  — Invariante 8 nennt jetzt vier Auslöser; „Ablauf: Bearbeiten und Liefern" um
  den Knopf erweitert. [CONTEXT.md](../../CONTEXT.md) — Begriff **In die
  Zwischenablage** neu, **Lieferung** und **Workbench** nachgezogen.
  [AGENTS.md](../../AGENTS.md) — Projektabsatz und Ausschlussregel: der Knopf
  ist kein bewusstes „Transkript kopieren", also bleibt die History aus.
* **Drift gebogen**: Der Eintrag von heute früh („Bearbeiten liefert") führte
  „Kein Kopier-Knopf" als Abgrenzung und „Lieferung nur auf Knopfdruck" als
  verworfen. Richtig ist: verworfen bleibt der Knopf als **einziger** Weg; der
  Knopf **als zweiter** Weg ist jetzt entschieden. Die Abgrenzung in
  `CONTEXT.md` ist ersetzt, der alte Log-Eintrag bleibt als Chronik stehen.
* **Verifikation**: `okf-check --root docs/ai` grün.

## 2026-11-19 — Bearbeiten liefert in die Zwischenablage

* **Creation**: Regel „Bearbeiten liefert" — beide Workbench-Reiter sind
  editierbar; wer eine bearbeitete Ansicht verlässt, schreibt ihren Text
  bedingungslos in die Zwischenablage (kein Dialog, kein Zurücklegen des alten
  Inhalts); maßgeblich ist die zuletzt bearbeitete Ansicht; kein Einfügen.
* **Update**: [DECISIONS.md](DECISIONS.md) — neuer Eintrag vom 2026-11-19 (23),
  „Zwischenablage genau einmal, atomar" um den Erweiterungssatz ergänzt.
  [DOMAIN.md](DOMAIN.md) — Invariante 8 von „genau einmal pro Diktat" auf „hält
  immer den Text, der im Fenster steht" umgestellt; neuer Abschnitt „Ablauf:
  Bearbeiten und Liefern". [CONTEXT.md](../../CONTEXT.md) — **Bearbeiten** neu,
  **Lieferung** und **Workbench** nachgezogen, Abgrenzung „Kein Kopier-Knopf".
  [HANDOFF.md](HANDOFF.md) — offener Desktop-Auslöser. [STATE.md](STATE.md) —
  Entscheidungszahl 23.
* **Verworfen**: Lieferung nur auf Knopfdruck, Rückfrage vor dem Überschreiben,
  alten Inhalt aufheben, Bearbeiten nur im polierten Reiter, Poliert-Reiter
  einfrieren.
* **Offen**: das Ereignis „verlassen" auf dem Desktop (Fokusverlust,
  Fensterschließen oder Knopf) — auf Android ist es die geschlossene Tastatur.
* **Grenze**: Android bleibt bei `polished-recognition` (#166), mit getrenntem
  Code (Entscheidung 2026-11-15); die Lieferregel gilt dort sinngemäß.
* **Verifikation**: Dokumentenkonsistenz geprüft (kein Widerspruch in
  `CONTEXT.md`/`DOMAIN.md`/`DECISIONS.md`); `okf-check --root docs/ai` grün
  (6 Konzepte, 0 Warnungen).

## 2026-11-16 — Sitzungsschluss: offene Fragen der Einfüge-Entscheidung

* **Update**: [HANDOFF.md](HANDOFF.md) — Schritt 3 nennt jetzt #10 (Konverter)
  als dritten Linux-Baustein; die offenen Entscheidungen sind aufgeteilt in
  **Hotkey-Mechanik** (Hook vs. dritter Hotkey, hängt an Push-to-talk),
  **Einfügen** (entschieden als Einstellung; offen sind Default `same_window`
  und der Schlüsselname `insert_after_dictation`) und **#9 Installer/Signatur**;
  Zeiger auf die Lesefassung des Umsetzungsplans.
* **Update**: [STATE.md](STATE.md) — Nächster Schritt und Verifikationsabsatz
  nennen #4 und #10 als erste `cargo`-Commits.
* **Verworfen**: nichts; die Superseded-Einträge dieses Tages stehen im
  vorherigen Eintrag.
* **Verifikation**: `okf-check --root docs/ai` grün.

## 2026-11-16 — Einfügen als Einstellung, Lieferung als CF_HTML

* **Creation**: [DOMAIN.md](DOMAIN.md) um `### CF_HTML` (Kopfzeile,
  Byte-Offsets, Fragment-Marker) erweitert; Invariante 8 um das optionale
  Einfügen und den Ausschluss bei **Prompt anwenden**.
* **Update**: [DECISIONS.md](DECISIONS.md) um „Einfügen ist eine Einstellung"
  (drei Werte, Default `same_window`, keine UIPI-Prüfung, keine
  Zielfenster-Reaktivierung); [CONTEXT.md](../../CONTEXT.md) um **Einfügen** und
  **Lieferung**; [INTEGRATION.md](INTEGRATION.md) von der Einfüge-Maschinerie
  befreit; [PITFALLS.md](PITFALLS.md) korrigiert; `README.md`-Abgrenzung
  angepasst. Neues Sub-Issue #10 (Markdown → `CF_HTML`) an #3.
* **Verworfen**: Delayed Render, Format-Snapshot, Read-Receipt, UIPI-Meldung,
  Zielfenster-Reaktivierung — sie setzen ein Zurücklegen der Zwischenablage
  voraus, das es nicht gibt.
* **Drift gebogen**: [STATE.md](STATE.md) behauptete, `PITFALLS.md` existiere
  nicht; [HANDOFF.md](HANDOFF.md) trug „Datei anlegen" und vier offene Fragen,
  von denen zwei entschieden sind.
* **Verifikation**: `okf-check --root docs/ai` grün.

## 2026-11-16 — Projektregeln aus opencode-helpers, Fallen nach PITFALLS.md

* **Creation**: [PITFALLS.md](PITFALLS.md) — die Fallstricke aus Audio/STT, Text
  und Einfügen sowie Bedienung, jetzt mit `sources` und Fußnoten statt als
  Prosa-Block im Handoff.
* **Update**: [HANDOFF.md](HANDOFF.md) auf das reduziert, was sein Name sagt
  (wo man anfängt); [DECISIONS.md](DECISIONS.md) um „Korrigieren heißt Hören
  reparieren" ergänzt (Prinzip aus dem `protokoll`-Skill).
  `AGENTS.md` um Knowledge Bootstrap, Skill-Trigger, gh-Konventionen,
  Repository/Kontakt und Projektidentität erweitert.
* **Verworfen**: `CONVENTIONS.md` und `ARCHITECTURE.md` vorerst anzulegen (kein
  Abnehmer — `ARCHITECTURE.md` erst mit dem ersten Code); sichtbare Flag-Marker
  im polierten Transkript (im Brief unbrauchbar).
* **Verifikation**: `okf-check --root docs/ai` grün.

## 2026-11-16 — Referenz: Tauri/Windows-Integration

* **Creation**: [INTEGRATION.md](INTEGRATION.md) — wie Handy (Tauri 2.11.5) und
  OpenWhispr die Windows-Bausteine lösen: Single Instance, Hotkey-Backends,
  Low-Level-Hook (`handy-keys`), Delayed-Render-Paste mit Read-Receipt,
  UIPI-Erkennung, Desired-State-Tray, Autostart, Bundler, Audio-Architektur.
  Belege als `sources` im Frontmatter und als Fußnoten im Text.
* **Update**: [index.md](index.md) um das neue Konzept ergänzt.
* **Verworfen**: Handys Legacy-Paste-Pfad als Vorbild (liest und schreibt nur
  Text, verliert also alle anderen Clipboard-Formate); `handy-keys` und
  `handy-recorder` als Dependencies (Ein-Personen-Crates mit Wochen-Churn).
* **Korrektur an der eigenen Annahme**: Der Low-Level-Hook ist bei fokussierter
  Admin-App blind — das Schlucken der Leertaste funktioniert nur zwischen
  Prozessen gleicher Integritätsstufe, `RegisterHotKey` dagegen weiter.
* **Verifikation**: `okf-check --root docs/ai` grün.

## 2026-11-16 — Epic #3 ausgegrillt, Bundle auf OKF v0.2 gebracht

* **Creation**: [DOMAIN.md](DOMAIN.md), [DECISIONS.md](DECISIONS.md),
  [HANDOFF.md](HANDOFF.md) und [STATE.md](STATE.md) neu geschrieben; dazu
  [index.md](index.md), [log.md](log.md) und dieses Envelope-Verzeichnis.
  `CONTEXT.md` auf das neue Vokabular umgestellt und mit Envelope versehen.
* **Update**: Datenmodell von drei Tabellen auf zwei geschrumpft. Gestrichen:
  `chunk`, `seq`, `handed_over_seq`, `quelle`, `pinned`, `status`, `closed_at`,
  `zielsprache`, `ton`, `archiviert`, `default_model`, `polished_prompt_id`,
  `polished_model`, `polished_at`. Neu: `audio_dir` als einziges Zustandsfeld,
  Arbeitsverzeichnis mit `NNN.wav`/`NNN.txt`, zehn Invarianten, FIFO statt Ring,
  „Prompt anwenden" statt Play.
* **Ausgeführt**: Kommentar an #3 gesetzt; Issues #1, #4, #5, #6, #7, #8, #9 mit
  neuen Bodies, Titel von #4/#7/#8 angepasst; #2 geschlossen (duale Lizenz
  `MIT OR Apache-2.0`, `LICENSE-MIT` + `LICENSE-APACHE`).
* **OKF-Korrektur**: `status: active` ist kein OKF-Wert (§5.4) — alle Dateien auf
  `stable`; `generated.by` auf die Actor-Konvention `<producer>/<version>`
  umgestellt; `index.md` und `log.md` ergänzt, ohne die `docs/ai/` kein
  konformes Bundle ist (§11).
* **Verworfen**: die drei Recherchen, die zu diesem Ergebnis führten, als
  Dateien abzulegen — die Belege stehen als `sources` in
  [HANDOFF.md](HANDOFF.md).
* **Verifikation**: 20 Entscheidungen, 10 Invarianten; grep auf Restvokabeln
  (`Ring`, `Play`, `Delta`, `Rohtextblock`, `pinned`, `handed_over_seq`,
  `zielsprache`, `archiviert`, `chunk`) außerhalb der bewussten Abgrenzungen
  ohne Treffer. `cargo`-Prüfungen entfallen, solange kein Crate existiert
  (`AGENTS.md`, Abschnitt Verifikation).

## 2026-11-15 — Spezifikation angelegt

* **Creation**: `README.md`, `CONTEXT.md`, `docs/ai/DOMAIN.md`,
  `docs/ai/DECISIONS.md`, `docs/ai/HANDOFF.md`, `docs/ai/STATE.md`,
  `AGENTS.md`; Epic #3 mit acht Sub-Issues (#1, #2, #4–#9).
