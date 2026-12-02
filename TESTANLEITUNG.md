# Testanleitung v0.1 — Diktatwerkstatt auf think (GNOME/Wayland)

Stand: 2026-12-02. Diese Anleitung ist die **Live-Abnahme** der offenen Issues
#7 (Workbench), #14 (Linux-Schale) und #17 (AppImage) und beantwortet damit
auch die offenen Wayland-Fragen des Linux-Spikes #12. Erwartete Dauer: ~20–30
Minuten plus ein Neustart-Test.

## Was getestet wird

`~/Applications/diktatwerkstatt/Diktatwerkstatt-0.1.0-x86_64.AppImage`
(86 MiB, WebKitGTK gebündelt; neu bauen: `scripts/build-appimage.sh`).

Drei globale Hotkeys — **diktieren roh**, **diktieren poliert**,
**pausieren/fortsetzen** (Umschalter: erster Druck startet, zweiter beendet;
beide Diktier-Hotkeys beenden eine laufende Aufnahme). Unter Wayland wird
**nicht automatisch eingefügt** (E4): der Text liegt nach dem Abschluss in der
Zwischenablage, du drückst **Strg+V** selbst. Die Transkription läuft über die
echte API (Default: Groq — `whisper-large-v3`, Politur `llama-3.3-70b-versatile`).

## Vorbereitung (einmalig, ~2 Minuten)

1. **API-Schlüssel besorgen:** einen Groq-Key erstellen (console.groq.com).
   Anderer Anbieter: später in `~/.config/diktatwerkstatt/config.json` die
   `base_url`/`model` je Endpunkt (`stt`, `llm`) anpassen.
2. **Schlüssel hinterlegen** (kommt in den Secret Service, nie in eine Datei):

   ```sh
   printf '%s' 'gsk_…' | ~/Applications/diktatwerkstatt/Diktatwerkstatt-0.1.0-x86_64.AppImage --appimage-extract-and-run --set-key
   ```

   Erfolgsmeldung: „API-Schluessel liegt im Secret Service …". (Alternative:
   nach dem ersten App-Start in der echten Sitzung dasselbe mit dem Binary.)
3. **Fähigkeiten prüfen** (Soll-Zustand für deine Sitzung):

   ```sh
   ~/Applications/diktatwerkstatt/Diktatwerkstatt-0.1.0-x86_64.AppImage --appimage-extract-and-run --dry-run
   ```

   Erwartet: Sitzung Wayland, Portal vorhanden, `global_hotkey: ja`,
   `foreground_window: nein`, `insert_keystroke: nein`, Ausschluss „keine"
   (ist eine bewusste Ehrlichkeit, kein Fehler).

## Start und Erst-Einwilligung

1. Im Dateimanager das AppImage öffnen („Erlauben und starten"). Beim ersten
   Start registriert die App sich selbst: `~/.local/share/applications/
   at.priv.graf.Diktatwerkstatt.desktop` + Icon, und schreibt den
   Autostart-Eintrag mit dem aktuellen `$APPIMAGE`-Pfad.
2. **Hotkeys brauchen den richtigen Startweg** (gemessene Falle: Prozesse
   ohne systemd-App-Scope passieren das Portal-Gate nie): nach der
   Selbstregistrierung die App beenden und **aus der GNOME-Übersicht**
   (Super-Taste → „Diktatwerkstatt") starten. Jetzt erscheint der
   **Erst-Einwilligungs-Dialog** des GlobalShortcuts-Portals: drei Shortcuts
   mit Vorschlägen (`Ctrl+Alt+D` / `Ctrl+Alt+P` / `Ctrl+Alt+K`) — du kannst
   eigene Kombinationen setzen. Bestätigen.
3. **Tray:** Sichtbarkeit braucht die AppIndicator-Erweiterung (GNOME 50
   zeigt SNI-Symbole sonst nicht). Ohne Erweiterung ist das **Fenster** die
   Zustandsanzeige — es erscheint über die Übersicht oder einen zweiten Start
   (Single-Instance öffnet die laufende Instanz).

## Der Test

**A. Diktat roh, end-to-end**
1. Ziel-App öffnen (z. B. LibreOffice Writer, Texteditor), Cursor hinein.
2. Hotkey **diktieren roh** → sprechen (2–3 Sätze; für die Fragment-Naht
   gern > 25 s am Stück sprechen) → Hotkey nochmal.
3. Beobachten: Zustand `RECORDING` (Tray blinkt / Fenster-Zustandsleiste),
   dann `TRANSCRIBING`, dann fertig. **Strg+V** in die Ziel-App: der Text
   kommt. In der Workbench wächst der Rohtext-Reiter mit (Fenster öffnen
   und zusehen, falls du magst).
4. Kontrolliert wird: die Zwischenablage war **vor** dem Abschluss unberührt;
   unter Wayland erfolgt **kein** automatisches Einfügen.

**B. Diktat poliert**
1. Workbench öffnen → Prompt-Bibliothek: **einen System-Prompt und einen
   User-Prompt anlegen** (die Bibliothek startet leer) und beide auswählen.
   Beispiel System-Prompt: „Du bist ein Korrektor für Diktate: repariere
   Erkennungsfehler, ändere weder Stil noch Aussage; Namen, Zahlen, Daten
   und Beträge nur bei sicherer Lesart. Gib das korrigierte Transkript
   aus, nichts anderes." Beispiel User-Prompt: „Poliere das folgende
   Transkript ins gehobene Schriftdeutsch; Zielsprache Deutsch."
2. Hotkey **diktieren poliert** → sprechen → beenden → nach der Politur
   Strg+V: polierter Text. Ohne Auswahl verweigert die App ehrlich
   (`PromptChoiceMissing`-Hinweis im Fenster, kein Absturz).

**C. Workbench**
- FIFO-Liste links: Diktate nachlesen und auswählen.
- Rohtext bearbeiten und **Reiter wechseln** ⇒ das Polierte wird sichtbar
  verworfen **und** der bearbeitete Text landet bedingungslos in der
  Zwischenablage (kein Einfügen). Gleiches bei Diktatwechsel und
  Fensterschließen.
- Knopf **„In die Zwischenablage"**: liefert den sichtbaren Reiter jederzeit
  (poliert = validiertes HTML-Fragment; Roh = reiner Text mit `<p>`).
- **„Prompt anwenden"**: politur eine anderes Mal — schreibt das polierte
  Transkript in die Zwischenablage, fügt nie ein.
- **„Neues Diktat aus der Zwischenablage"**: Text in die Zwischenablage
  kopieren, Knopf drücken — erscheint als neues Diktat in der FIFO-Liste.
- **„Anhängen"** an ein älteres Diktat; während einer laufenden
  Transkription wird es mit Hinweis verweigert.

**D. Pause/Fortsetzen**
- Während einer Aufnahme den dritten Hotkey drücken: Zustand `PAUSED`,
  nochmal: Aufnahme läuft weiter. Beenden wie gewohnt.

**E. Neustart-Bindung (die offene Spike-Frage 2)**
1. App beenden (Tray-Menü „Beenden" bzw. Fenster schließen + Prozess enden)
   und **aus der Übersicht neu starten**.
2. Erwartung: Die Hotkeys sind **ohne erneuten Dialog** sofort gebunden.
3. Bonus: Datei `~/Applications/diktatwerkstatt/…AppImage` umbenennen, App
   einmal starten, `~/.config/autostart/at.priv.graf.Diktatwerkstatt.desktop`
   zeigt auf den **neuen** Pfad.

**F. Offene Aufnahme wieder aufnehmen**
- App während einer laufenden Aufnahme hart beenden (`kill`), neu starten:
  die Wiederaufnahme transkribiert die restlichen Fragmente und schließt ab.

## Notieren für die Rückmeldung (an mich)

1. Hat die Erst-Einwilligung funktioniert — und nach welchem Startweg
   (Direktstart oder Übersicht)? Reagierte der Dialog beim ersten Start
   aus dem Dateimanager?
2. Hielt die Hotkey-Bindung den Neustart?
3. Tray sichtbar (AppIndicator-Erweiterung vorhanden?) — wenn ja: stimmen die
   Zustands-Icons, blinkt es bei Aufnahme?
4. Nähte bei langen Diktaten hörbar ok (keine Wortverluste/Verdopplungen)?
5. Politur: brauchbar? Fehlermeldungen wörtlich mitnehmen.
6. Auffälliges jeder Art: Fenster (läuft über XWayland durch den
   AppImage-Hook — Verträglichkeit ist explizit ein Prüfpunkt),
   Zwischenablage-Manager, Zustandsanzeige, Timing.

## Bekannte Ehrlichkeit (keine Fehler)

- Unter Wayland wird nie automatisch eingefügt (E4) — Strg+V gehört zum Ablauf.
- Der Clipboard-Ausschluss ist auf Linux „Hoffnung, keine Zusage" (E5): ein
  installierter Clipboard-Manager könnte Diktate behalten; GNOME selbst hat
  keine Zwischenablage-History.
- Aus SSH-Sitzungen sind Hotkey-Bindung und Tray nie prüfbar (cgroup-Gate,
  gemessen) — alles Obige gehört in deine echte Sitzung.
- Der `.deb`-Weg von #17 ist bewusst vertagt; ebenso die Übernahme des
  Standard-Prompts aus `polished-recognition` in die Prompt-Bibliothek
  (Nachläufe nach der Abnahme).
