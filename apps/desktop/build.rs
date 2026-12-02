fn main() {
    // Tauris ACL verlangt die Command-Namen des eigenen Fensters auch fuer
    // die App selbst (tauri-build 2 erzeugt je Name ein `allow-<name>`);
    // die Capability-Datei `capabilities/default.json` nennt sie. Wer hier
    // einen Command vergisst, sieht ihn im Frontend als „not allowed".
    let manifest = tauri_build::AppManifest::new().commands(&[
        "start_daten",
        "lese_diktat",
        "korrigiere_rohtext",
        "setze_poliert",
        "verlasse_ansicht",
        "kopiere_ansicht",
        "neues_diktat",
        "anhaengen",
        "prompt_anwenden",
        "prompt_anlegen",
        "prompt_aendern",
        "prompt_loeschen",
        "auswahl_setzen",
    ]);
    if let Err(error) =
        tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
    {
        panic!("tauri-build scheitert: {error:#}");
    }
}
