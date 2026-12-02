#!/usr/bin/env bash
# =============================================================================
# Baut das startfertige AppImage der Diktatwerkstatt (Issue #17, E7).
#
# Ein Aufruf, alles frisch: Release-Build der Schale, AppDir-Assembly mit
# zeichengenauer E8-Desktop-Datei und Icon, Bündelung über linuxdeploy mit dem
# GTK-Plugin (WebKitGTK & Co. wandern mit — die Datei wird groß, das ist
# dokumentiert und akzeptiert, E7), Auslieferung nach
# ~/Applications/diktatwerkstatt/, danach drei Prüfungen: AppDir (E8),
# AppImage-Inhalt (Extrakt) und --dry-run-Smoke-Test gegen das nackte Binary.
#
# Bewusst NICHT gebündelt (E7): die Tray-Bibliothek libayatana-appindicator3.
# Gebündeltes AppIndicator bricht das Theming; das AppImage verlangt sie vom
# Host -- --exclude-library 'libayatana-*' unten. Der Smoke-Test merkt davon
# nichts, weil --dry-run das Tray nie anfasst; auf dem Host muss
# libayatana-appindicator3-1 installiert sein, sonst startet das Tray nicht.
#
# Aufruf:
#   scripts/build-appimage.sh                     voller Lauf (Standard)
#   scripts/build-appimage.sh --pruefen <Pfad>    nur die AppDir-Prüfung
#                                                 (E8-Desktop-Datei, Icon,
#                                                 Binary) gegen einen AppDir-
#                                                 oder Extrakt-Pfad
#
# Ergebnis: ~/Applications/diktatwerkstatt/Diktatwerkstatt-<Version>-x86_64.AppImage
# (liegt außerhalb des Repos; Bauzwischenprodukte unter target/ sind gitignored).
#
# Werkzeuge: cargo, linuxdeploy-x86_64.AppImage und
# linuxdeploy-plugin-gtk.sh (beide erwartet in ~/.local/bin oder $PATH).
# appimagetool wird nicht gebraucht — es steckt als Plugin in linuxdeploy.
# =============================================================================
set -euo pipefail

FEHLER() { echo "FEHLER: $*" >&2; exit 1; }
SCHRITT() { echo; echo "== $*"; }

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CRATE="diktatwerkstatt-desktop"   # Cargo-Paketname der Schale
BIN_NAME="diktatwerkstatt"        # Binary-Name (default-run der Schale)

# Die App-ID aus ihrer Einzelquelle (E8): app_id.rs. Wer hier einen festen
# String einträgt, schafft eine zweite Wahrheit -- das Skript bricht ab,
# wenn die Konstante nicht lesbar ist.
APP_ID="$(grep -oP 'pub const APP_ID: &str = "\K[^"]+' \
  "$REPO/apps/desktop/src/app_id.rs" || true)"
[ -n "$APP_ID" ] || FEHLER "App-ID nicht aus app_id.rs lesbar (E8-Einzelquelle)."

# Versionsprüfung: der Dateiname des AppImage darf nicht lügen —
# tauri.conf.json (Namensquelle) und Cargo.toml müssen übereinstimmen.
VERSION="$(grep -m1 -oP '"version"\s*:\s*"\K[^"]+' \
  "$REPO/apps/desktop/tauri.conf.json" || true)"
CARGO_VERSION="$(grep -m1 -oP '^version\s*=\s*"\K[^"]+' \
  "$REPO/apps/desktop/Cargo.toml" || true)"
[ -n "$VERSION" ] || FEHLER "Version nicht aus tauri.conf.json lesbar."
[ "$VERSION" = "$CARGO_VERSION" ] \
  || FEHLER "Versionen driften: tauri.conf.json=$VERSION vs. Cargo.toml=$CARGO_VERSION."

# Prüft einen AppDir-Baum (vor dem Packen) oder ein entpacktes AppImage:
# Desktop-Datei zeichengenau E8 (Dateiname = App-ID), Name, Icon-Verweis,
# Kategorien, StartupWMClass, Icon-Datei, Binary.
# Gegenprobe-fähig: ein falsch benanntes oder falsch gefülltes
# at.priv.graf.*.desktop wird hier rot.
pruefe_appdir() {
    local dir="$1"
    local desktop="$dir/usr/share/applications/$APP_ID.desktop"
    [ -f "$desktop" ] \
      || FEHLER "Desktop-Datei fehlt oder heißt nicht zeichengenau E8: $desktop"
    grep -qx "Name=Diktatwerkstatt" "$desktop" \
      || FEHLER "Name= stimmt nicht: $desktop"
    grep -qx "Icon=$APP_ID" "$desktop" \
      || FEHLER "Icon= trägt nicht die App-ID (E8): $desktop"
    grep -q "^Categories=.*Office" "$desktop" \
      || FEHLER "Categories= ohne Office: $desktop"
    grep -q "^StartupWMClass=$BIN_NAME" "$desktop" \
      || FEHLER "StartupWMClass=$BIN_NAME fehlt: $desktop"
    [ -n "$(find "$dir/usr/share/icons" -type f -name "$APP_ID.png" -print -quit 2>/dev/null)" ] \
      || FEHLER "Icon $APP_ID.png fehlt unter $dir/usr/share/icons"
    [ -f "$dir/usr/bin/$BIN_NAME" ] \
      || FEHLER "Binary fehlt: $dir/usr/bin/$BIN_NAME"
}

# Nur-Prüfen-Modus: gegen einen bestehenden AppDir- oder Extrakt-Pfad.
if [ "${1:-}" = "--pruefen" ]; then
    [ -n "${2:-}" ] || FEHLER "--pruefen braucht einen AppDir-Pfad."
    pruefe_appdir "$2"
    echo "Prüfung grün: Desktop-Datei (E8), Icon und Binary stimmen in '$2'."
    exit 0
fi

# --- 1. Release-Build -------------------------------------------------------
export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null 2>&1 \
  || FEHLER "cargo nicht gefunden — ist ~/.cargo/bin im PATH?"
SCHRITT "Release-Build der Schale (WebKitGTK-Linken dauert Minuten) …"
( cd "$REPO" && cargo build --release -p "$CRATE" ) \
  || FEHLER "cargo build --release fehlgeschlagen — kein Packen eines alten Binarys."

BINARY="$REPO/target/release/$BIN_NAME"
[ -f "$BINARY" ] || FEHLER "Release-Binary fehlt: $BINARY"

# --- 2. Frische-Bedingung ---------------------------------------------------
# Kein altes Binary packen: ist irgendeine Quelle neuer als das Binary,
# bricht der Lauf ab (Gegenprobe: Baustschritt auskommentieren + Quelle
# anfassen ⇒ klarer Fehlschlag hier, statt eines veralteten AppImage).
STALE="$(find "$REPO/apps/desktop/src" "$REPO/apps/desktop/ui" \
  "$REPO/apps/desktop/Cargo.toml" "$REPO/apps/desktop/build.rs" \
  "$REPO/apps/desktop/tauri.conf.json" "$REPO/Cargo.lock" \
  -type f -newer "$BINARY" -print -quit 2>/dev/null || true)"
[ -z "$STALE" ] \
  || FEHLER "Release-Binary ist älter als die Quellen (z. B. $STALE) — erst neu bauen."

# --- 3. AppDir-Assembly ------------------------------------------------------
APPDIR="$REPO/target/appimage/AppDir"
rm -rf "$REPO/target/appimage"
mkdir -p "$APPDIR/usr/bin" \
         "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/128x128/apps"
install -m 0755 "$BINARY" "$APPDIR/usr/bin/$BIN_NAME"

# Desktop-Datei zeichengenau E8: Dateiname = App-ID, Icon = App-ID.
# Exec ohne Pfad — appimagetool schreibt beim Packen den AppImage-Namen.
# Categories: genau EINE Hauptkategorie (Office) + TextTools als Zusatz —
# zwei Hauptkategorien melden desktop-file-validate als Hint (App erschiene
# doppelt im Menü), gemessen 2026-12-02.
# StartupWMClass: GTK leitet die Klasse von g_get_prgname() ab, und das ist
# der Basisname von argv[0] — hier also der Binary-Name (Live-Prüfpunkt:
# xprop WM_CLASS in echter Sitzung).
cat > "$APPDIR/usr/share/applications/$APP_ID.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Diktatwerkstatt
Comment=Diktierwerkstatt — professionelle Texte ohne Tippen
Exec=$BIN_NAME
Icon=$APP_ID
Terminal=false
Categories=Office;TextTools;
StartupWMClass=$BIN_NAME
EOF

install -m 0644 "$REPO/apps/desktop/icons/icon.png" \
  "$APPDIR/usr/share/icons/hicolor/128x128/apps/$APP_ID.png"

SCHRITT "AppDir-Prüfung (E8) …"
pruefe_appdir "$APPDIR"

# --- 4. Bündelung: linuxdeploy + GTK-Plugin ----------------------------------
export PATH="$HOME/.local/bin:$PATH"
LINUXDEPLOY="$(command -v linuxdeploy-x86_64.AppImage || true)"
[ -n "$LINUXDEPLOY" ] || FEHLER "linuxdeploy-x86_64.AppImage nicht gefunden (erwartet in ~/.local/bin)."
[ -x "$(command -v linuxdeploy-plugin-gtk.sh || true)" ] \
  || FEHLER "linuxdeploy-plugin-gtk.sh nicht gefunden (erwartet in ~/.local/bin)."

ABLAGE="$HOME/Applications/diktatwerkstatt"
mkdir -p "$ABLAGE"

SCHRITT "linuxdeploy mit GTK-Plugin — WebKitGTK & Co. wandern ins AppDir …"
# ARCH braucht das AppImage-Ausgabe-Plugin; DEPLOY_GTK_VERSION=3 erzwingt
# den GTK3-Weg (die Schale linkt libgtk-3). Das Ausgabe-Plugin nimmt den
# Namen über LDAI_OUTPUT und schreibt ihn ins **aktuelle Verzeichnis** —
# eine Verzeichnis-Variable gibt es in diesem Plugin-Build nicht (gemessen
# 2026-12-02, Strings des Plugins: nur LDAI_OUTPUT, kein *_DIR), deshalb
# läuft der Aufruf aus dem Ablageverzeichnis. libayatana-* bleibt draußen
# (E7): die Tray-Bibliothek wird ohnehin erst zur Laufzeit gedlopen't und
# kommt vom Host; der Exclude ist die doppelte Absicherung.
( cd "$ABLAGE" \
  && ARCH=x86_64 \
     DEPLOY_GTK_VERSION=3 \
     LDAI_OUTPUT="Diktatwerkstatt-$VERSION-x86_64.AppImage" \
     "$LINUXDEPLOY" --appimage-extract-and-run \
       --appdir "$APPDIR" \
       --executable "$APPDIR/usr/bin/$BIN_NAME" \
       --desktop-file "$APPDIR/usr/share/applications/$APP_ID.desktop" \
       --exclude-library "libayatana-*" \
       --plugin gtk \
       --output appimage ) \
  || FEHLER "linuxdeploy fehlgeschlagen (siehe Ausgabe oben)."

APPIMAGE="$ABLAGE/Diktatwerkstatt-$VERSION-x86_64.AppImage"
[ -f "$APPIMAGE" ] || FEHLER "AppImage wurde nicht abgelegt: $APPIMAGE"

# --- 5. AppImage-Inhalt prüfen (Extrakt) --------------------------------------
SCHRITT "AppImage extrahieren und Inhalt prüfen …"
EXTRAKT="$(mktemp -d)"
trap 'rm -rf "$EXTRAKT"' EXIT
( cd "$EXTRAKT" && "$APPIMAGE" --appimage-extract >/dev/null 2>&1 ) \
  || FEHLER "--appimage-extract fehlgeschlagen: $APPIMAGE"
pruefe_appdir "$EXTRAKT/squashfs-root"
rm -rf "$EXTRAKT"; trap - EXIT

# --- 6. Smoke-Test: --dry-run aus dem AppImage ---------------------------------
# Über --appimage-extract-and-run, damit kein FUSE-Mount nötig ist (SSH,
# Container). Der Fähigkeitssatz muss derselben sein wie beim nackten
# Binary — jede Abweichung ist ein Fund und bricht den Lauf.
SCHRITT "Smoke-Test: --dry-run aus dem AppImage vs. nacktes Binary …"
RAUS_APPIMAGE="$("$APPIMAGE" --appimage-extract-and-run --dry-run 2>&1)" \
  || { printf '%s\n' "$RAUS_APPIMAGE" >&2; FEHLER "Dry-run aus dem AppImage fehlgeschlagen."; }
RAUS_BINARY="$("$BINARY" --dry-run 2>&1)" \
  || { printf '%s\n' "$RAUS_BINARY" >&2; FEHLER "Dry-run des nackten Binarys fehlgeschlagen."; }
if [ "$RAUS_APPIMAGE" != "$RAUS_BINARY" ]; then
    echo "Abweichung AppImage vs. nacktes Binary:"
    diff <(printf '%s\n' "$RAUS_BINARY") <(printf '%s\n' "$RAUS_APPIMAGE") || true
    FEHLER "Fähigkeitssatz aus dem AppImage weicht vom nackten Binary ab."
fi
printf '%s\n' "$RAUS_APPIMAGE"

SCHRITT "Fertig."
du -h "$APPIMAGE"
sha256sum "$APPIMAGE"
echo "Gegenprobe-Modus für die Prüfung: scripts/build-appimage.sh --pruefen <AppDir-Pfad>"
