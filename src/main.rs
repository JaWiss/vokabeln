use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "Vokabeltrainer",
        options,
        Box::new(|_cc| Ok(Box::new(VokabelApp::default()))),
    )
}

// ---------- Datenstrukturen ----------

#[derive(Clone)]
struct Vokabel {
    deutsch: String,
    englisch: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Modus {
    Karteikarten,
    Eingabe,
    Auswahl,
    Verwalten,
    Importieren,
}

#[derive(PartialEq, Clone, Copy)]
enum Richtung {
    DeEn,
    EnDe,
    Gemischt,
}

/// Eine Vokabel-Paarung, wie sie in der JSON-Datei gespeichert wird.
#[derive(Serialize, Deserialize, Clone)]
pub struct VokabelEintrag {
    pub id: String,
    pub language1: String,
    pub language2: String,
    pub word_lang1: String,
    pub word_lang2: String,
    pub attempts: u32,
    pub successes: u32,
    pub file: String,
}

/// Ergebnis eines Imports, damit die UI den Nutzer informieren kann.
pub struct ImportErgebnis {
    pub datei: String,
    pub anzahl: usize,
    pub duplikate: Vec<String>,
    pub ungueltig: Vec<String>,
}

/// Liest eine CSV-Datei (Trennzeichen `;`, erste Zeile = die beiden Sprachen)
/// und speichert alle Vokabeln als `<file>.json`.
/// Doppelte Wörter (gleiches Wort in Sprache 1) werden entfernt, nur der erste Eintrag bleibt.
pub fn import_file(path: &str, file: &str) -> Result<ImportErgebnis, String> {
    if file.is_empty() || !file.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
        return Err("Der Dateiname darf nur Buchstaben, Zahlen, \"-\" und \"_\" enthalten.".to_owned());
    }
    let ziel = format!("{file}.json");
    if Path::new(&ziel).exists() {
        return Err(format!("{ziel} existiert bereits. Wähle einen anderen Namen."));
    }

    let content = fs::read_to_string(path)
        .map_err(|e| format!("Datei konnte nicht gelesen werden: {e}"))?;
    let content = content.trim_start_matches('\u{feff}'); // BOM entfernen

    // Leere Zeilen überspringen, Zeilennummern bleiben erhalten
    let mut lines = content
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());

    let (_, header) = lines.next().ok_or("Die Datei ist leer.")?;
    let cols: Vec<&str> = header.split(';').map(str::trim).collect();
    if cols.len() < 2 || cols[0].is_empty() || cols[1].is_empty() {
        return Err(
            "Die erste Zeile muss die beiden Sprachen enthalten, z. B. \"Französisch;Deutsch\"."
                .to_owned(),
        );
    }
    let (language1, language2) = (cols[0], cols[1]);

    let mut gesehen: HashSet<String> = HashSet::new();
    let mut eintraege: Vec<VokabelEintrag> = Vec::new();
    let mut duplikate: Vec<String> = Vec::new();
    let mut ungueltig: Vec<String> = Vec::new();

    for (idx, line) in lines {
        let nr = idx + 1;
        let teile: Vec<&str> = line.split(';').map(str::trim).collect();
        if teile.len() < 2 || teile[0].is_empty() || teile[1].is_empty() {
            ungueltig.push(format!("Zeile {nr}: \"{}\" (übersprungen)", line.trim()));
            continue;
        }
        if !gesehen.insert(teile[0].to_lowercase()) {
            duplikate.push(format!("Zeile {nr}: \"{}\" war doppelt und wurde entfernt", teile[0]));
            continue;
        }
        eintraege.push(VokabelEintrag {
            id: format!("{}_{}", file, eintraege.len() + 1),
            language1: language1.to_owned(),
            language2: language2.to_owned(),
            word_lang1: teile[0].to_owned(),
            word_lang2: teile[1].to_owned(),
            attempts: 0,
            successes: 0,
            file: file.to_owned(),
        });
    }

    if eintraege.is_empty() {
        return Err("Die Datei enthält keine gültigen Vokabeln.".to_owned());
    }

    let json = serde_json::to_string_pretty(&eintraege)
        .map_err(|e| format!("JSON-Fehler: {e}"))?;
    fs::write(&ziel, json).map_err(|e| format!("Speichern fehlgeschlagen: {e}"))?;

    Ok(ImportErgebnis {
        datei: ziel,
        anzahl: eintraege.len(),
        duplikate,
        ungueltig,
    })
}

/// Minimaler Zufallsgenerator (xorshift), damit kein extra Crate nötig ist.
struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(88172645463325252);
        Rng(nanos | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Mehrere richtige Antworten können mit "/" getrennt werden, z. B. "Auto/Wagen".
fn ist_richtig(eingabe: &str, antwort: &str) -> bool {
    let e = eingabe.trim().to_lowercase();
    !e.is_empty() && antwort.split('/').any(|a| a.trim().to_lowercase() == e)
}

// ---------- App ----------

struct VokabelApp {
    vokabeln: Vec<Vokabel>,
    modus: Modus,
    richtung: Richtung,
    rng: Rng,

    // aktuelle Frage
    aktuell: usize,
    de_nach_en: bool,
    aufgedeckt: bool,
    eingabe: String,
    ergebnis: Option<bool>,
    optionen: Vec<String>,
    richtig_idx: usize,
    gewaehlt: Option<usize>,
    fokus: bool,

    // Statistik
    richtig: u32,
    falsch: u32,

    // Vokabeln hinzufügen
    neu_de: String,
    neu_en: String,

    // Import
    import_pfad: String,
    import_name: String,
    import_meldung: Option<Result<ImportErgebnis, String>>,
}

impl Default for VokabelApp {
    fn default() -> Self {
        let mut app = Self {
            vokabeln: Vec::new(),    // später aus Datei laden
            modus: Modus::Verwalten, // ohne Vokabeln direkt zum Hinzufügen
            richtung: Richtung::DeEn,
            rng: Rng::new(),
            aktuell: 0,
            de_nach_en: true,
            aufgedeckt: false,
            eingabe: String::new(),
            ergebnis: None,
            optionen: Vec::new(),
            richtig_idx: 0,
            gewaehlt: None,
            fokus: true,
            richtig: 0,
            falsch: 0,
            neu_de: String::new(),
            neu_en: String::new(),
            import_pfad: String::new(),
            import_name: String::new(),
            import_meldung: None,
        };
        app.neue_frage();
        app
    }
}

impl VokabelApp {
    fn neue_frage(&mut self) {
        self.aufgedeckt = false;
        self.eingabe.clear();
        self.ergebnis = None;
        self.gewaehlt = None;
        self.optionen.clear();
        self.fokus = true;

        let n = self.vokabeln.len();
        if n == 0 {
            return;
        }

        let mut neu = self.rng.below(n);
        if n > 1 {
            while neu == self.aktuell {
                neu = self.rng.below(n);
            }
        }
        self.aktuell = neu;

        self.de_nach_en = match self.richtung {
            Richtung::DeEn => true,
            Richtung::EnDe => false,
            Richtung::Gemischt => self.rng.below(2) == 0,
        };

        if self.modus == Modus::Auswahl {
            self.baue_optionen();
        }
    }

    fn frage_text(&self) -> String {
        let vok = &self.vokabeln[self.aktuell];
        if self.de_nach_en {
            vok.deutsch.clone()
        } else {
            vok.englisch.clone()
        }
    }

    fn antwort_text(&self) -> String {
        let vok = &self.vokabeln[self.aktuell];
        if self.de_nach_en {
            vok.englisch.clone()
        } else {
            vok.deutsch.clone()
        }
    }

    fn baue_optionen(&mut self) {
        let richtige = self.antwort_text();

        // Falsche Antworten sammeln (ohne Duplikate)
        let mut kandidaten: Vec<String> = Vec::new();
        for (i, vok) in self.vokabeln.iter().enumerate() {
            if i == self.aktuell {
                continue;
            }
            let a = if self.de_nach_en { &vok.englisch } else { &vok.deutsch };
            if *a != richtige && !kandidaten.contains(a) {
                kandidaten.push(a.clone());
            }
        }

        // Bis zu 3 zufällige falsche auswählen
        let mut optionen: Vec<String> = Vec::new();
        while optionen.len() < 3 && !kandidaten.is_empty() {
            let i = self.rng.below(kandidaten.len());
            optionen.push(kandidaten.swap_remove(i));
        }

        // Richtige Antwort an zufälliger Position einfügen
        let pos = self.rng.below(optionen.len() + 1);
        optionen.insert(pos, richtige);

        self.richtig_idx = pos;
        self.optionen = optionen;
    }

    fn bewerten(&mut self, korrekt: bool) {
        if korrekt {
            self.richtig += 1;
        } else {
            self.falsch += 1;
        }
    }

    // ---------- UI-Teile ----------

    fn ui_frage(&self, ui: &mut egui::Ui) {
        let (von, nach) = if self.de_nach_en {
            ("Deutsch", "Englisch")
        } else {
            ("Englisch", "Deutsch")
        };
        ui.label(format!("{} → {}", von, nach));
        ui.add_space(8.0);
        ui.label(RichText::new(self.frage_text()).size(36.0).strong());
        ui.add_space(8.0);
    }

    fn ui_karteikarten(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style())
            .inner_margin(20.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                self.ui_frage(ui);
                ui.separator();

                if self.aufgedeckt {
                    ui.label(
                        RichText::new(self.antwort_text())
                            .size(30.0)
                            .color(Color32::LIGHT_BLUE),
                    );
                } else {
                    ui.label(RichText::new("???").size(30.0).weak());
                }
            });

        ui.add_space(10.0);

        if !self.aufgedeckt {
            if ui.button("Antwort zeigen").clicked() {
                self.aufgedeckt = true;
            }
        } else {
            ui.horizontal(|ui| {
                if ui.button("✔ Gewusst").clicked() {
                    self.bewerten(true);
                    self.neue_frage();
                }
                if ui.button("✘ Nicht gewusst").clicked() {
                    self.bewerten(false);
                    self.neue_frage();
                }
            });
        }
    }

    fn ui_eingabe(&mut self, ui: &mut egui::Ui) {
        self.ui_frage(ui);

        let offen = self.ergebnis.is_none();
        let antwort_feld = ui.add_enabled(
            offen,
            egui::TextEdit::singleline(&mut self.eingabe).hint_text("Übersetzung eingeben …"),
        );

        if offen {
            if self.fokus {
                antwort_feld.request_focus();
                self.fokus = false;
            }
            let enter = antwort_feld.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(6.0);
            if ui.button("Prüfen").clicked() || enter {
                let ok = ist_richtig(&self.eingabe, &self.antwort_text());
                self.ergebnis = Some(ok);
                self.bewerten(ok);
            }
        } else {
            ui.add_space(6.0);
            if self.ergebnis == Some(true) {
                ui.colored_label(Color32::GREEN, "✔ Richtig!");
            } else {
                ui.colored_label(
                    Color32::RED,
                    format!("✘ Falsch. Richtig wäre: {}", self.antwort_text()),
                );
            }
            ui.add_space(6.0);
            if ui.button("Weiter").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.neue_frage();
            }
        }
    }

    fn ui_auswahl(&mut self, ui: &mut egui::Ui) {
        self.ui_frage(ui);

        if self.vokabeln.len() < 4 {
            ui.colored_label(
                Color32::YELLOW,
                "Hinweis: Mit weniger als 4 Vokabeln gibt es auch weniger Antwortmöglichkeiten.",
            );
        }

        for (i, opt) in self.optionen.clone().iter().enumerate() {
            let mut text = RichText::new(opt).size(20.0);
            if let Some(g) = self.gewaehlt {
                if i == self.richtig_idx {
                    text = text.color(Color32::GREEN);
                } else if i == g {
                    text = text.color(Color32::RED);
                }
            }
            let button = egui::Button::new(text).min_size(egui::vec2(300.0, 36.0));
            if ui.add(button).clicked() && self.gewaehlt.is_none() {
                self.gewaehlt = Some(i);
                self.bewerten(i == self.richtig_idx);
            }
        }

        if let Some(g) = self.gewaehlt {
            ui.add_space(8.0);
            if g == self.richtig_idx {
                ui.colored_label(Color32::GREEN, "✔ Richtig!");
            } else {
                ui.colored_label(Color32::RED, "✘ Leider falsch.");
            }
            if ui.button("Weiter").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.neue_frage();
            }
        }
    }

    fn ui_importieren(&mut self, ui: &mut egui::Ui) {
        ui.label("Vokabeldatei (CSV) importieren:");
        ui.small("Format: erste Zeile = die beiden Sprachen, danach pro Zeile Wort1;Wort2");
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label("Datei:");
            ui.text_edit_singleline(&mut self.import_pfad);
            if ui.button("Durchsuchen …").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv", "txt"])
                    .pick_file()
                {
                    self.import_pfad = p.display().to_string();
                }
            }
        });

        ui.horizontal(|ui| {
            ui.label("Dateiname:");
            ui.text_edit_singleline(&mut self.import_name);
        });
        ui.small("Wird gespeichert als <Dateiname>.json, z. B. \"franzoesisch1\" → franzoesisch1.json");

        ui.add_space(8.0);
        if ui.button("Importieren").clicked() {
            let pfad = self.import_pfad.trim();
            let name = self.import_name.trim();

            self.import_meldung = Some(if pfad.is_empty() || name.is_empty() {
                Err("Bitte Datei und Dateiname angeben.".to_owned())
            } else {
                import_file(pfad, name)
            });
        }

        ui.add_space(6.0);
        egui::ScrollArea::vertical().show(ui, |ui| match &self.import_meldung {
            Some(Ok(erg)) => {
                ui.colored_label(
                    Color32::GREEN,
                    format!("✔ {} Vokabeln gespeichert in {}", erg.anzahl, erg.datei),
                );
                if !erg.duplikate.is_empty() {
                    ui.add_space(4.0);
                    ui.colored_label(
                        Color32::YELLOW,
                        format!("⚠ {} doppelte Einträge entfernt:", erg.duplikate.len()),
                    );
                    for d in &erg.duplikate {
                        ui.label(format!("• {d}"));
                    }
                }
                if !erg.ungueltig.is_empty() {
                    ui.add_space(4.0);
                    ui.colored_label(
                        Color32::YELLOW,
                        format!("⚠ {} ungültige Zeilen übersprungen:", erg.ungueltig.len()),
                    );
                    for u in &erg.ungueltig {
                        ui.label(format!("• {u}"));
                    }
                }
            }
            Some(Err(text)) => {
                ui.colored_label(Color32::RED, format!("✘ {text}"));
            }
            None => {}
        });
    }

    fn ui_verwalten(&mut self, ui: &mut egui::Ui) {
        ui.label("Neue Vokabel hinzufügen:");
        ui.horizontal(|ui| {
            ui.label("Deutsch:");
            let de_feld = ui.text_edit_singleline(&mut self.neu_de);
            ui.label("Englisch:");
            let en_feld = ui.text_edit_singleline(&mut self.neu_en);

            let enter = en_feld.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Hinzufügen").clicked() || enter)
                && !self.neu_de.trim().is_empty()
                && !self.neu_en.trim().is_empty()
            {
                self.vokabeln.push(Vokabel {
                    deutsch: self.neu_de.trim().to_owned(),
                    englisch: self.neu_en.trim().to_owned(),
                });
                self.neu_de.clear();
                self.neu_en.clear();
                de_feld.request_focus(); // Cursor zurück ins erste Feld
            }
        });
        ui.small("Tipp: Mehrere richtige Antworten mit \"/\" trennen, z. B. \"car/automobile\".");

        ui.separator();
        ui.label(format!("{} Vokabeln:", self.vokabeln.len()));

        let mut loeschen: Option<usize> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, vok) in self.vokabeln.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("🗑").clicked() {
                        loeschen = Some(i);
                    }
                    ui.label(format!("{}  =  {}", vok.deutsch, vok.englisch));
                });
            }
        });
        if let Some(i) = loeschen {
            self.vokabeln.remove(i);
        }
    }
}

impl eframe::App for VokabelApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Vokabeltrainer");

            // Modus-Auswahl
            let alter_modus = self.modus;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.modus, Modus::Karteikarten, "Karteikarten");
                ui.selectable_value(&mut self.modus, Modus::Eingabe, "Eingabe");
                ui.selectable_value(&mut self.modus, Modus::Auswahl, "Multiple Choice");
                ui.selectable_value(&mut self.modus, Modus::Verwalten, "Vokabeln");
                ui.selectable_value(&mut self.modus, Modus::Importieren, "Importieren");
            });
            if alter_modus != self.modus {
                self.neue_frage();
            }

            // Richtung + Statistik (nur beim Lernen)
            if !matches!(self.modus, Modus::Verwalten | Modus::Importieren) {
                let alte_richtung = self.richtung;
                ui.horizontal(|ui| {
                    ui.label("Richtung:");
                    ui.selectable_value(&mut self.richtung, Richtung::DeEn, "DE → EN");
                    ui.selectable_value(&mut self.richtung, Richtung::EnDe, "EN → DE");
                    ui.selectable_value(&mut self.richtung, Richtung::Gemischt, "Gemischt");
                });
                if alte_richtung != self.richtung {
                    self.neue_frage();
                }

                ui.horizontal(|ui| {
                    ui.label(format!("✔ {}   ✘ {}", self.richtig, self.falsch));
                    if ui.small_button("Zurücksetzen").clicked() {
                        self.richtig = 0;
                        self.falsch = 0;
                    }
                });
            }

            ui.separator();

            match self.modus {
                Modus::Verwalten => self.ui_verwalten(ui),
                Modus::Importieren => self.ui_importieren(ui),
                _ if self.vokabeln.is_empty() => {
                    ui.label("Keine Vokabeln vorhanden. Füge im Tab „Vokabeln“ welche hinzu.");
                }
                Modus::Karteikarten => self.ui_karteikarten(ui),
                Modus::Eingabe => self.ui_eingabe(ui),
                Modus::Auswahl => self.ui_auswahl(ui),
            }
        });
    }
}