---
type: State
title: Zustand
description: Was existiert, was noch nicht, und wie man es prüft.
tags: [zustand]
generated: { by: opencode/general, at: 2026-12-02T12:00:00Z }
status: stable
---

# Zustand

## Existiert

| Artefakt | Stand |
|---|---|
| `Cargo.toml` | Workspace (Edition 2024, `resolver = "3"`, `rust-version` 1.89), Abhängigkeiten zentral: `rusqlite` 0.43 (`bundled`), `chrono`, `thiserror` |
| `crates/core` | **Domäne aus #4**: `store.rs` (zwei `STRICT`-Tabellen, `user_version = 1`, WAL/`synchronous = FULL`), `fragments.rs` (Arbeitsverzeichnis `NNN.wav`/`NNN.txt`, `.tmp` + `rename`), `error.rs` (typisierte Fehler) |
| `crates/core/src/delivery.rs` | **Konverter aus #10**: `deliver(markdown) -> Delivery { html, text }` — constrained Markdown als semantisches Fragment (`p`, `h1`–`h6`, `ul`/`li`, `strong`), geordnete Listen als Text mit Ziffern, alles andere als `DeliveryError` mit Zeile und Konstrukt; kein `CF_HTML`-Umschlag |
| `crates/core/src/stt.rs`, `llm.rs`, `providers.rs`, `secrets.rs` | **Clients aus #6** (2026-12-02): `stt.rs` — `POST /audio/transcriptions` (`verbose_json`, Wort-Zeitstempel), Text aus `words[]`, Retry-Leiter (3 Versuche, 1 s/2 s, nur Netz/5xx/429), 400-Fallbacks (erst `prompt` samt Sitzungs-Abschaltung, dann `timestamp_granularities`), `transcribe_fragment` mit Naht-Verdrahtung (`upload`/`prompt`/`trim_echo` nur bei konditionierter Naht) und exponentiellem Backoff bis Erfolg (Obergrenze als typisierter Fehler, `.wav` bleibt liegen); `llm.rs` — `POST /chat/completions`, **ein** Aufruf über das ganze Transkript, `finish_reason=length` und `context_length_exceeded` als typisierte Fehler, nie kürzen; `providers.rs` — Presets als Daten (STT: Groq/OpenAI/lokal, LLM inkl. Ollama/LM Studio); `secrets.rs` — `SecretStore`-Trait (Implementierung gehört der Schale #14) |
| `crates/core/tests/stt_llm.rs` | 31 Tests gegen einen lokalen Mock auf 127.0.0.1 (`std::net`, kein echtes Netz): words-Rekonstruktion gegen lügendes `text`-Feld, Stille, leerer/fehlender `words[]`, 400-Fallbacks, 429/5xx-Leiter, Timeout, fehlender Schlüssel, `/models`, Naht (Pre-roll/Prompt/Echo-Trim), Fragment-Runden mit Obergrenze, LLM ein-Aufruf/zu groß/abgeschnitten/leer/429/Timeout |
| `crates/core/src/capabilities.rs`, `engine.rs` | **Fast Path aus #8** (2026-12-02): `capabilities.rs` — die Fähigkeitsleiter als Datentypen (`Capabilities` mit `global_hotkey` bis `audio_host`, E2) und die Degradationsregel (`InsertPolicy::effective`: `same_window` ohne `foreground_window` ⇒ `never`, nie `always`); `engine.rs` — die Zustände `IDLE, RECORDING, PAUSED, TRANSCRIBING, POLISHING, READY, POLISHED, FEHLER` (ein Fehlerzustand), Ereignisse (`DictateRaw`/`DictatePolished` als Umschalter, `TogglePause` nur in Aufnahme/Pause, `FragmentCommitted`, `AudioComplete`) und Effekte als Daten (`Effect`), eine **reine** Zustandsmaschine ohne I/O; die `Engine` orchestriert `Store` (`begin_dictation`, `finish_transcription`, `set_polished`), `Transcribe`/`Polish`-Traits (Adapter für die ureq-Clients: `SttTranscriber` mit Speicher-Vorfragment, `LlmPolisher`) und die Einfüge-Politik über opake `WindowToken` (nie ins eigene Fenster, auch bei `always`; Degradation; höchstens ein Einfügen pro Abschluss, nie bei „Prompt anwenden"); Lieferung genau **einmal** beim Abschluss (Rohtext als einzelnes maskiertes `<p>`, poliert über `deliver`, Rohtext-Rückfall bei Politur- oder Lieferfehler, Stille liefert nichts), Wiederaufnahme über `Store::open_dictations`/`resume` (Naht kahl, fügt nie ein); `Error::PromptChoiceMissing` verweigert „diktieren poliert" ohne Auswahl |
| `crates/core/tests/fastpath.rs` | 17 Tests mit Fakes (kein Fenster, kein Netz, kein Tray): volles Diktat ohne Fenster (genau ein `WriteClipboard`, Tray-Endzustand, Zwischenablage vorher unberührt), Wayland/X11-Fähigkeitensätze, Degradation `same_window → never`, eigenes Fenster nie auch bei `always`, polierte Nutzlast aus `deliver` mit eingefügtem Abschluss, Politurfehler/Unlieferbarkeit ⇒ Rohtext-Rückfall, Stille ohne Lieferung, Pause nur in Aufnahme/Pause, beide Hotkeys beenden (Modus bleibt), Promptwahl-Verweigerung, STT-Fehler hält Diktat offen (Neustart holt nach), Wiederaufnahme mit/ohne Verzeichnis, Rohtext-Edit verwirft Politur |
| `crates/core/src/audio/` | **DSP-Kern aus #5**: `pcm.rs` (Hochpass 80 Hz mit `i16`-Quantisierung, Rahmenpegel, Upload-Konditionierung, WAV), `silence.rs` (Q, Achse `0,65·M + 100`, Flächenzentroid, Zwangsschnitt), `seam.rs` (Q-Gate, Pre-roll, Prompt ≤ 96 Zeichen, Echo-Trim ≤ 8 Token, Überlappung), `fragmenter.rs` (Slice 21 s, Suchfenster 6,3 s, Spool, `NNN.wav`, Worker) |
| `crates/core/tests/invarianten.rs` | 15 Tests: einer je Invariante, dazu die halb geschriebene `.txt`, die leere `.txt`, die 999-Grenze, die Wiederaufnahme, die Prompt-Bibliothek |
| `crates/core/tests/audio.rs` | 26 Tests: die exakten Kotlin-Schnittwerte („bist"-Regression, Frikativ-Ausschluss, 25-Hz-Brummen, Flüsterregime, Verstärkungsinvarianz, Raumwechsel), Hochpass/Rahmenpegel, Upload-Konditionierung, WAV-Rundlauf |
| `crates/core/tests/naht.rs` | 28 Tests: Prompt-Carry-over, Echo-Trim (inkl. Fehlgriff-Toleranz), Token-Überlappung, Policy-Grenzen (`Q == quality_min` bleibt kahl), Pre-roll/Upload |
| `crates/core/tests/fragmentierung.rs` | 19 Tests: Slice/Suchfenster, Lückenlosigkeit aus den Dateien, genau N Dateien, Pause im Fenster, früher Dip unsichtbar, Rest ganz, Q-Gate und Policies, Flüsterregime, 999-Grenze sticky, Spool-Trim, Worker (Byte-Exaktheit, Schreibfehler) |
| `crates/core/tests/lieferung.rs` | 22 Tests: die neun Fälle aus #10 (Umlaute byte-gleich, `h1`–`h6`, `ul`/`li`, `strong`, geordnete Liste als Text, typisierte Fehler, leere Nutzlast, kein abschließender Umbruch, kein Umschlag), dazu Grenzen des Parsers (Zeile im Fehler, offenes Fett, `-5` kein Marker, CRLF, Maskierung, `[1]` bleibt Text) |
| `README.md` | Beschreibung, Abgrenzung, Architekturbild, Lizenz — drei Ziele, ein Kern |
| `CONTEXT.md` | Vokabular inkl. **Plattformschale**, **Fähigkeitsleiter**, **Diktierplatz**, bewusster Abgrenzungen und Zustandsübergängen |
| `docs/ai/DOMAIN.md` | zwei Tabellen, zehn Invarianten, **Fähigkeitsleiter**, Abläufe, Arbeitsverzeichnis, Lieferformate je Plattform, Fehlerfälle |
| `docs/ai/INTEGRATION.md` | Referenz: wie Handy/OpenWhispr die Bausteine lösen, mit Linux- und macOS-Spalte, mit Quellen; „was wir übernehmen" ist auf Zwischenablage, Tray und Hotkeys zusammengeschrumpft |
| `docs/ai/PITFALLS.md` | Referenz: Fallstricke aus Audio, STT, Textübergabe, Bedienung, **Windows**, **Linux/Wayland**, **Linux/X11** und **macOS**, mit Quellen; X11 und Windows gemessen, macOS und Wayland-Fragen 3/5/7 noch aus dem Bau |
| `docs/ai/DECISIONS.md` | 37 Entscheidungen, je mit verworfener Alternative — darunter die Beschlusslage E1–E10 vom 2026-11-16 |
| `docs/ai/index.md`, `docs/ai/log.md` | OKF-Bundle-Einstieg (`okf_version: "0.2"`) und Persistenz-Chronik |
| `docs/ai/HANDOFF.md` | Reihenfolge der nächsten Sitzung inkl. VM-Lage und Provisioning-Befund |
| `docs/ai/STATE.md` | diese Datei |
| `AGENTS.md` | Stack, Schichtungsregel, Verifikationsbefehle |
| `LICENSE-MIT`, `LICENSE-APACHE` | dual lizenziert, `MIT OR Apache-2.0` |
| Issues | Epic #3 mit offenen Sub-Issues #7–#9 und #12–#18; #1, #2, #4, #5, #6, #8, #10, #11, #19 und #20 geschlossen (#1 Windows-Spike, #6 STT-/LLM-Client, #8 Fast Path, #19 claw, #20 think provisioniert); #3 ausgegrillt |

## Existiert nicht

- Kein `apps/` — keine Plattformschale, keine Workbench, kein Tray, keine
  Zwischenablage. **Kein Audio-Gerät**: die Aufnahme (cpal) gehört zur Schale;
  die DSP-Seite dahinter steht seit #5 (`crates/core/src/audio/`). Der Kern ist
  da, die Schalen fehlen.
- Keine CI: die drei `cargo`-Befehle laufen von Hand, vor jedem Commit.
- Keine Windows-VM auf think: qemu, libvirt, OVMF und swtpm sind installiert,
  es ist aber noch kein Gast definiert.
- Kein Netz im Kern: `rusqlite` ist gebündelt, `cargo test` braucht nach dem
  ersten Bau weder Netz noch Hardware noch eine laufende App.

## Verifikation

Im Workspace-Wurzelverzeichnis, auf **think** mit
`export PATH="$HOME/.cargo/bin:$PATH"` (die Agent-Shell findet `cargo` sonst
nicht, siehe `PITFALLS.md`, „Linux und Wayland"):

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Grün heißt hier: die 142 Testergebnisse laufen durch — 15 Invarianten, 26 DSP, 28
Naht, 19 Fragmentierung, 22 Lieferung, 31 STT/LLM und ein Doctest —, ohne App,
ohne Netz, ohne
Audio-Hardware. Ein Test zählt nur, wenn er die Aussage bricht: am 2026-11-21
gegengeprüft an drei Invarianten (Append-Sperre, Lückenprüfung, Reihenfolge im
Abschluss), an zwei DSP-Eigenschaften (Suchfenster ignoriert ⇒ vier
Fragmentierungstests rot; Q-Gate auf „immer" ⇒ drei Nahttests rot) und an drei
Konverter-Regeln (geordnete Liste als `<ol>` ⇒ zwei Tests rot; kursiv
durchgereicht ⇒ ein Test rot; kein `&`-Escaping ⇒ ein Test rot); am 2026-12-02
an drei Client-Regeln (Prompt-Fallback entfernt ⇒ ein Test rot; `trim_echo` aus
der Naht-Verdrahtung entfernt ⇒ ein Test rot; `words[]`-Rekonstruktion durch
das `text`-Feld ersetzt ⇒ ein Test rot, sieben Mitzeuginnen).

Daneben bleibt die Dokumentenkonsistenz: `CONTEXT.md` ist die Quelle der Begriffe,
`DOMAIN.md` die Quelle der Invarianten; wer einen Begriff ändert, ändert ihn
zuerst dort.

Ohne Hardware testbar bleibt der Fast Path (#8), sobald die **Fähigkeitsleiter**
existiert: ein Fake mit `{foreground_window: nein, insert_keystroke: nein}` ist
Wayland, einer mit `{ja, ja}` ist X11 oder Windows.

## Nächster Schritt

**#7 Workbench**, danach #8 Fast Path. Der STT-/LLM-Client (#6) steht seit
2026-12-02 und verdrahtet die Naht-Bausteine aus #5 — `Committed::stitched`
entscheidet über `upload`/`prompt`, danach `trim_echo`, und `condition` geht
vor den Upload; die Schale ruft pro Fragment `transcribe_fragment` und hält
dazu das Vorfragment im Speicher. Der echte Cloud-Test (Whisper-Server und
Cloud-Endpunkt) gehört zum End-to-End-Nutzertest, nicht zur Testleiter. Der
Konverter (#10) steht seit 2026-11-21 und liefert beide Nutzlasten; das
Schreiben auf die Zwischenablage und den `CF_HTML`-Umschlag baut #8/#16.

Parallel dazu die Spikes (`docs/ai/HANDOFF.md`, Schritt 4): **#12 Linux-Spike**,
dessen X11-Teil gemessen ist (elite, 2026-11-21: `XGrabKey`,
`_NET_ACTIVE_WINDOW`, XTEST, Zwischenablage, Tray, Audio). Offen sind die
Wayland-Fragen 2 (Erst-Einwilligung des Portals über einen Neustart), 3
(Injection in GTK/Writer/Brave) und 5/7 auf GNOME.
