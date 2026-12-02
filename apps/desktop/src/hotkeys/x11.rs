//! Der X11-Rückfallkanal: globale Hotkeys über `XGrabKey`, Vordergrundfenster
//! über `_NET_ACTIVE_WINDOW`, Einfügen über XTEST — **ein** Strg+V, kein
//! Tippen von Text (die Serialisierungsfalle entfällt damit; ein Transkript
//! tippen kostete gemessen ~25 ms pro Zeichen, PITFALLS).
//!
//! Baustellenvorgaben aus `docs/ai/PITFALLS.md`, alle gemessen auf elite
//! (Xubuntu 26.04.1, XFCE 4.20.7, 2026-11-21) — **bindend**:
//!
//! - **vier Grabs je Kombination**: `plain`, `+Lock`, `+Mod2`,
//!   `+Lock+Mod2` — sonst ist der Hotkey bei aktivem CapsLock stumm. Eine
//!   Fremdbelegung meldet sich als `BadAccess (error_code=10)`.
//! - **`Ctrl+Alt+F<n>` ist tabu**: der X-Server behandelt die Kombination
//!   vor jedem Client-Grab; der Hotkey feuerte nie, und ein XTEST-Anschlag
//!   schaltete den Bildschirm wirklich auf eine Textkonsole.
//! - **`_NET_ACTIVE_WINDOW` hat zwei Items** — immer nur das erste lesen,
//!   die Fenster-ID validieren (tote IDs enden in `BadWindow`);
//!   `PointerRoot` (0x1) heißt „kein Fenster".
//! - **Eingabefokus ist oft ein Kindfenster** — Fenster-ID und Fokus nie
//!   gleichsetzen; maßgeblich ist das erste Item der Property.
//!
//! Die Ereignisroutine läuft in einem eigenen Faden mit blockierendem
//! `wait_for_event`; das XTEST-Einfügen öffnet pro Aufruf seine eigene
//! Verbindung (der Server injiziert serverseitig, die Verbindung ist egal),
//! damit nie auf den Ereignisfaden gewartet werden muss.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use diktatwerkstatt_core::WindowToken;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, GrabMode, ModMask};
use x11rb::protocol::xtest::ConnectionExt as XTestExt;
use x11rb::rust_connection::RustConnection;

use crate::hotkeys::Hotkey;

/// Die Modifikatormasken der vier Grabs: `plain`, `+Lock`, `+Mod2`,
/// `+Lock+Mod2` (bindend, siehe Moduldoku). Als rohe `u32`, weil `ModMask`
/// (x11rb-Newtype) keine Bit-Operatoren traegt.
pub fn grab_mods() -> [u32; 4] {
    let lock = u32::from(ModMask::LOCK);
    let mod2 = u32::from(ModMask::M2);
    [0, lock, mod2, lock | mod2]
}

/// X11-Fehler der Schale — typisiert, mit Handlungsanweisung, kein Stillsagen.
#[derive(Debug, thiserror::Error)]
pub enum HotkeyError {
    /// Kein X-Server (unter Wayland ohnehin falscher Weg).
    #[error("kein X-Server erreichbar: {0}")]
    Display(String),
    /// Fremdbelegung — `X_GrabKey` antwortete `BadAccess`.
    #[error(
        "Kombination {combination:?} ist fremdbelegt (X_GrabKey: BadAccess). Bitte in \
         ~/.config/diktatwerkstatt/config.json eine freie Kombination eintragen und neu starten."
    )]
    Taken { combination: String },
    /// `Ctrl+Alt+F<n>` — der Server schaltet vor jedem Grab um.
    #[error(
        "Kombination {combination:?} mit Strg+Alt+F<n> ist tabu: der X-Server behandelt sie \
         vor jedem Client-Grab (VT-Wechsel, gemessen, PITFALLS)."
    )]
    Vt { combination: String },
    /// Unverständlicher Belegungsausdruck.
    #[error("Kombination {combination:?} ist unverständlich: {message}")]
    Syntax {
        combination: String,
        message: String,
    },
    /// XTEST fehlt — Einfügen unmöglich, liefern geht weiter.
    #[error("XTEST ist nicht verfügbar: {0}")]
    NoXtest(String),
}

/// Eine Tastenkombination als gegrabte Form: Modifikatoren plus Keysym.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combination {
    /// Modifikatormaske (Control, Mod1/Alt; Lock und Mod2 kommen aus den
    /// vier Grabs dazu).
    pub mods: u32,
    /// Der Keysym, z. B. `0x64` für `d`.
    pub keysym: u32,
}

/// Zerlegt einen Belegungsausdruck der Form `"<Ctrl><Alt>D"` (GTK-Syntax,
/// wie die Vorschläge in der Konfiguration) in Modifikatoren und Keysym.
///
/// Verstanden werden `<Ctrl>`, `<Alt>`, `<Shift>`, `<Super>` und als Taste ein
/// Buchstabe, eine Ziffer oder `F1` bis `F12`.
pub fn parse_combination(combination: &str) -> Result<Combination, HotkeyError> {
    let syntax = |message: &str| HotkeyError::Syntax {
        combination: combination.to_owned(),
        message: message.to_owned(),
    };
    let mut mods = 0u32;
    let mut rest = combination;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            return Err(syntax("oeffnende Klammer ohne Ende"));
        };
        let end = open + close;
        let modifier = &rest[open + 1..end];
        mods |= match modifier {
            "Ctrl" | "Control" => u32::from(ModMask::CONTROL),
            "Alt" => u32::from(ModMask::M1),
            "Shift" => u32::from(ModMask::SHIFT),
            "Super" | "Meta" => u32::from(ModMask::M4),
            other => return Err(syntax(&format!("Modifikator <{other}> unbekannt"))),
        };
        rest = &rest[end + 1..];
    }
    let key = rest.trim();
    if key.is_empty() {
        return Err(syntax("keine Taste"));
    }
    let first = key.chars().next().expect("nicht leer");
    let keysym = if (first == 'F' || first == 'f') && key.len() > 1 {
        // F-Taste: `F1` bis `F12` (VT-Tabu prueft is_vt_switch).
        let number: u32 = key[1..]
            .parse()
            .map_err(|_| syntax("F-Taste ohne Nummer"))?;
        if !(1..=12).contains(&number) {
            return Err(syntax("F-Taste ausserhalb F1 bis F12"));
        }
        0xffbe + (number - 1)
    } else {
        match first {
            letter @ 'a'..='z' => u32::from(letter),
            letter @ 'A'..='Z' => u32::from(letter.to_ascii_lowercase()),
            digit @ '0'..='9' => u32::from(digit),
            _ => return Err(syntax("Taste nicht unterstuetzt")),
        }
    };
    Ok(Combination { mods, keysym })
}

/// Ist das die tabuisierte VT-Kombination `Strg+Alt+F<n>`? Der Server
/// behandelt sie vor jedem Client-Grab — kein Grab der Welt bekommt sie.
pub fn is_vt_switch(combination: Combination) -> bool {
    let function_keys = 0xffbe..=0xffc9;
    let control = u32::from(ModMask::CONTROL);
    let alt = u32::from(ModMask::M1);
    (combination.mods & control) == control
        && (combination.mods & alt) == alt
        && function_keys.contains(&combination.keysym)
}

/// Die Keysym-Suche im Tastatur-Layer: `min_keycode..=max_keycode`, jeder
/// Keycode trägt `keysyms_per_keycode` Keysyms.
struct Keyboard {
    keysyms: Vec<u32>,
    width: usize,
    min_keycode: u8,
}

impl Keyboard {
    fn load(conn: &RustConnection) -> Result<Self, HotkeyError> {
        let setup = conn.setup();
        let min = setup.min_keycode;
        let max = setup.max_keycode;
        let reply = conn
            .get_keyboard_mapping(min, max)
            .map_err(|error| HotkeyError::Display(format!("Keyboard-Layer: {error}")))?
            .reply()
            .map_err(|error| HotkeyError::Display(format!("Keyboard-Layer: {error}")))?;
        Ok(Self {
            keysyms: reply.keysyms,
            width: reply.keysyms_per_keycode as usize,
            min_keycode: min,
        })
    }

    /// Der Keycode, auf dessen erstem Level der Keysym liegt.
    fn keycode_of(&self, keysym: u32) -> Option<u8> {
        let width = self.width.max(1);
        self.keysyms
            .chunks_exact(width)
            .enumerate()
            .find(|(_, row)| row.first() == Some(&keysym))
            .map(|(index, _)| self.min_keycode + index as u8)
    }
}

/// Der gebundene Hotkey-Dienst — Grabs stehen, der Ereignisfaden läuft.
pub struct X11Hotkeys {
    conn: RustConnection,
    root: u32,
    /// Keycode → Aktion (die drei Hotkeys).
    actions: HashMap<u8, Hotkey>,
    /// Atom `_NET_ACTIVE_WINDOW`.
    active_atom: u32,
    own_xid: Arc<AtomicU64>,
}

impl X11Hotkeys {
    /// Verbindet, validiert die Kombinationen (VT-Tabu, Syntax) und setzt die
    /// vier Grabs je Kombination. Fremdbelegung (`BadAccess`) wird gemeldet,
    /// nicht uebergangen.
    pub fn bind(
        combinations: &[(Hotkey, &str)],
        own_xid: Arc<AtomicU64>,
    ) -> Result<Self, HotkeyError> {
        let (conn, screen) =
            x11rb::connect(None).map_err(|error| HotkeyError::Display(error.to_string()))?;
        let root = conn.setup().roots[screen].root;

        let keyboard = Keyboard::load(&conn)?;
        let mut actions = HashMap::new();
        for &(action, expression) in combinations {
            let combination = parse_combination(expression)?;
            if is_vt_switch(combination) {
                return Err(HotkeyError::Vt {
                    combination: expression.to_owned(),
                });
            }
            // Strg+Alt+D: Strg und Alt stehen in der Maske, Lock und Mod2
            // uebernehmen die vier Grabs.
            let Some(keycode) = keyboard.keycode_of(combination.keysym) else {
                return Err(HotkeyError::Display(format!(
                    "Keysym {combination:?} liegt auf keinem Keycode"
                )));
            };
            for extra in grab_mods() {
                let mods = combination.mods | extra;
                conn.grab_key(
                    false,
                    root,
                    // x11rb nimmt ModMask (Newtype ohne Bit-Operatoren);
                    // alle unsere Masken passen in ein Byte.
                    ModMask::from(mods as u8),
                    keycode,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .map_err(|error| HotkeyError::Display(format!("X_GrabKey: {error}")))?
                .check()
                .map_err(|error| {
                    // Fremdbelegung: error_code 10 ist BadAccess (gemessen).
                    if let x11rb::errors::ReplyError::X11Error(x11_error) = &error
                        && x11_error.error_code == 10
                    {
                        HotkeyError::Taken {
                            combination: expression.to_owned(),
                        }
                    } else {
                        HotkeyError::Display(format!("X_GrabKey: {error}"))
                    }
                })?;
            }
            actions.insert(keycode, action);
        }

        let active_atom = conn
            .intern_atom(false, b"_NET_ACTIVE_WINDOW")
            .map_err(|error| HotkeyError::Display(format!("_NET_ACTIVE_WINDOW: {error}")))?
            .reply()
            .map_err(|error| HotkeyError::Display(format!("_NET_ACTIVE_WINDOW: {error}")))?
            .atom;

        Ok(Self {
            conn,
            root,
            actions,
            active_atom,
            own_xid,
        })
    }

    /// Spawnt den Ereignisfaden: blockierendes `wait_for_event`, KeyPress →
    /// Vordergrundfenster lesen → Ereignis an den Laufzeit-Kanal.
    pub fn spawn(self, events: mpsc::Sender<super::ShellEvent>) {
        std::thread::spawn(move || event_loop(self, events));
    }

    /// Das erste (und einzige deklarierte) Item von `_NET_ACTIVE_WINDOW`.
    /// Parameterisiert für den Test — PointerRoot (0x1) und None (0x0)
    /// heissen: kein Fenster; die Validierung gegen den Server läuft
    /// getrennt (`read_active_window`).
    fn active_window_from_reply(value32: &[u32]) -> Option<u32> {
        match value32.first() {
            Some(id) if *id > 1 => Some(*id),
            _ => None,
        }
    }

    /// Liest und validiert das Vordergrundfenster — nur das ERSTE Item
    /// (Länge 1 deklariert), tote IDs geben `None` (gemessen: BadWindow
    /// kommt vor, PITFALLS).
    fn read_active_window(&self) -> Option<u32> {
        let reply = self
            .conn
            .get_property(false, self.root, self.active_atom, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let values: Vec<u32> = reply.value32()?.collect();
        let id = Self::active_window_from_reply(&values)?;
        // Validieren: get_window_attributes auf einer toten ID endet in
        // BadWindow — dann gibt es kein Vordergrundfenster, und die sichere
        // Seite ist kein Einfuegen.
        self.conn.get_window_attributes(id).ok()?.reply().ok()?;
        Some(id)
    }

    /// Das Fenster-Token fuer ein gedruecktes Hotkey: das eigene Fenster
    /// bekommt den Sentinel („nie ins eigene Fenster", E3), fremde ihre ID.
    fn window_token(&self, window: Option<u32>) -> Option<WindowToken> {
        let id = window?;
        let own = self.own_xid.load(Ordering::Relaxed);
        if own != 0 && u64::from(id) == own {
            Some(super::workbench_token())
        } else {
            Some(WindowToken::new(u64::from(id)))
        }
    }
}

fn event_loop(hotkeys: X11Hotkeys, events: mpsc::Sender<super::ShellEvent>) {
    loop {
        match hotkeys.conn.wait_for_event() {
            Ok(x11rb::protocol::Event::KeyPress(key_press)) => {
                if let Some(action) = hotkeys.actions.get(&key_press.detail).copied() {
                    // Vordergrundfenster zum Zeitpunkt des Drucks.
                    let foreground = hotkeys.window_token(hotkeys.read_active_window());
                    let _ = events.send(super::ShellEvent::Hotkey(action, foreground));
                }
            }
            // KeyRelease der gegrabten Tasten erreichen uns ebenfalls —
            // folgenlos (Umschalter kennt kein Key-up, E3).
            Ok(x11rb::protocol::Event::KeyRelease(_)) => {}
            // Protokollfehler (etwa tote IDs beim Property-Lesen) werden
            // geloggt, der Faden laeuft weiter.
            Ok(x11rb::protocol::Event::Error(error)) => {
                log::debug!("X11-Protokollfehler ignoriert: {error:?}");
            }
            Ok(_) => {}
            Err(error) => {
                log::error!("X11-Verbindung verloren: {error} — Hotkeys enden hier");
                let _ = events.send(super::ShellEvent::HotkeysFailed(format!(
                    "X11-Verbindung verloren: {error}"
                )));
                return;
            }
        }
    }
}

/// Fuegt ein: **ein** Strg+V ueber XTEST — kein Tippen von Text. Oeffnet eine
/// eigene Verbindung; der Text bleibt in jedem Fall in der Zwischenablage,
/// ein gescheitertes Einfuegen ist folgenlos (E-Entscheidung 2026-11-16).
///
/// Nur wenn die Engine `InsertKeystroke` emittiert — unter Wayland tut sie
/// das nie (`insert_keystroke: nein`, Degradation macht der Kern).
pub fn insert_paste() -> Result<(), HotkeyError> {
    let (conn, _) =
        x11rb::connect(None).map_err(|error| HotkeyError::Display(error.to_string()))?;
    let keyboard = Keyboard::load(&conn)?;
    // XTEST-Version anfragen: fehlt die Erweiterung, ist Einfuegen nein.
    conn.xtest_get_version(2, 2)
        .map_err(|error| HotkeyError::NoXtest(error.to_string()))?
        .reply()
        .map_err(|error| HotkeyError::NoXtest(error.to_string()))?;
    let ctrl = keyboard
        .keycode_of(0xffe3) // XK_Control_L
        .ok_or_else(|| HotkeyError::NoXtest("Keysym Control_L nicht gefunden".to_owned()))?;
    let v = keyboard
        .keycode_of(0x0076) // XK_v
        .ok_or_else(|| HotkeyError::NoXtest("Keysym v nicht gefunden".to_owned()))?;
    // Ein Strg+V: press Ctrl, press V, release V, release Ctrl — genau
    // dieses Muster, siehe paste_sequence().
    let result = (|| -> Result<(), x11rb::errors::ReplyError> {
        for (event, detail) in paste_sequence(ctrl, v) {
            conn.xtest_fake_input(event, detail, 0, x11rb::NONE, 0, 0, 0)
                .map_err(x11rb::errors::ReplyError::from)?
                .check()?;
        }
        conn.flush().map_err(x11rb::errors::ReplyError::from)?;
        Ok(())
    })();
    result.map_err(|error| HotkeyError::Display(format!("XTEST: {error}")))
}

/// Die XTEST-Ereignisfolge eines Strg+V — KeyPress 2, KeyRelease 3.
/// Rein, damit der Gegenbeweis testbar ist: **ein** V, kein Tippen.
pub fn paste_sequence(ctrl: u8, v: u8) -> Vec<(u8, u8)> {
    vec![(2, ctrl), (2, v), (3, v), (3, ctrl)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysator_versteht_die_drei_vorschlaege() {
        let d = parse_combination("<Ctrl><Alt>D").expect("gueltig");
        assert_eq!(d.mods, u32::from(ModMask::CONTROL) | u32::from(ModMask::M1));
        assert_eq!(d.keysym, u32::from('d'));
        let p = parse_combination("<Ctrl><Alt>P").expect("gueltig");
        assert_eq!(p.keysym, u32::from('p'));
        let k = parse_combination("<Ctrl><Alt>K").expect("gueltig");
        assert_eq!(k.keysym, u32::from('k'));
    }

    /// Gegenprobe: die Fentaste-Codierung ist tabu — der Validator lehnt
    /// `Strg+Alt+F<n>` ab, in keinem Test, in keinem Angebot.
    #[test]
    fn vt_kombinationen_sind_tabu() {
        let f3 = parse_combination("<Ctrl><Alt>F3").expect("gueltige Form");
        assert!(is_vt_switch(f3));
        let f12 = parse_combination("<Ctrl><Alt>F12").expect("gueltige Form");
        assert!(is_vt_switch(f12));
        let d = parse_combination("<Ctrl><Alt>D").expect("gueltige Form");
        assert!(!is_vt_switch(d));
    }

    /// Gegenprobe: ein Grab ohne Lock-Maske ist stumm bei CapsLock — die
    /// Maske muss alle vier Varianten enthalten (bindend, PITFALLS).
    #[test]
    fn vier_grabs_je_kombination_mit_lock_und_mod2() {
        let mods = grab_mods();
        assert_eq!(mods.len(), 4);
        assert!(mods.contains(&0), "plain fehlt: ohne Grab feuert nie etwas");
        assert!(
            mods.contains(&u32::from(ModMask::LOCK)),
            "Lock-Maske fehlt: stumm bei CapsLock"
        );
        assert!(mods.contains(&u32::from(ModMask::M2)), "Mod2 fehlt");
        assert!(
            mods.contains(&(u32::from(ModMask::LOCK) | u32::from(ModMask::M2))),
            "Lock+Mod2 fehlt"
        );
    }

    #[test]
    fn ungueltige_ausdruecke_werden_abgelehnt() {
        assert!(matches!(
            parse_combination("<Ctrl><Alt>"),
            Err(HotkeyError::Syntax { .. })
        ));
        assert!(matches!(
            parse_combination("<Strg><Alt>D"),
            Err(HotkeyError::Syntax { .. })
        ));
        assert!(matches!(
            parse_combination("<Ctrl><Alt>F13"),
            Err(HotkeyError::Syntax { .. })
        ));
    }

    /// Nur das ERSTE Item: die Property traegt zwei, gelesen wird eins
    /// (gemessen `[0x1e00003, 0x0]`, PITFALLS).
    #[test]
    fn aktives_fenster_nimmt_nur_das_erste_item() {
        let bytes = [0x1e00003u32, 0x0];
        assert_eq!(
            X11Hotkeys::active_window_from_reply(&bytes),
            Some(0x1e00003)
        );
        assert_eq!(X11Hotkeys::active_window_from_reply(&[0x0]), None);
        assert_eq!(X11Hotkeys::active_window_from_reply(&[0x1]), None);
        assert_eq!(X11Hotkeys::active_window_from_reply(&[]), None);
    }

    /// Ein Strg+V, kein Tippen: die Folge hat genau vier Ereignisse, V
    /// erscheint genau einmal, Strg umschliesst es.
    #[test]
    fn ein_strg_v_kein_tippen() {
        let sequence = paste_sequence(37, 55);
        assert_eq!(sequence.len(), 4);
        assert_eq!(sequence, vec![(2, 37), (2, 55), (3, 55), (3, 37)]);
        assert_eq!(sequence.iter().filter(|(_, d)| *d == 55).count(), 2);
        assert_eq!(sequence.first().copied(), Some((2, 37)));
        assert_eq!(sequence.last().copied(), Some((3, 37)));
    }

    /// Das eigene Fenster erhaelt den Sentinel (E3: nie ins eigene Fenster
    /// einfuegen), fremde ihre ID — mit Schalen-Tokens, ohne Server.
    #[test]
    fn eigenes_fenster_bekommt_den_sentinel() {
        // Ohne X-Server (reine Testumgebung) bleibt diese Probe aus — die
        // reine Logik ist in den anderen Tests geprueft; ein X11-Server in
        // cargo test waere eine Voraussetzung, die SSH nie einloest.
        let Ok((conn, _)) = x11rb::connect(None) else {
            return;
        };
        let hotkeys = X11Hotkeys {
            conn,
            root: 0,
            actions: HashMap::new(),
            active_atom: 0,
            own_xid: Arc::new(AtomicU64::new(0x1e00003)),
        };
        assert_eq!(
            hotkeys.window_token(Some(0x1e00003)),
            Some(super::super::workbench_token())
        );
        assert_eq!(
            hotkeys.window_token(Some(0x42)),
            Some(WindowToken::new(0x42))
        );
        assert_eq!(hotkeys.window_token(None), None);
    }
}
