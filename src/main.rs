use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Hauptordner für alle Vokabeldateien. Darin gibt es einen Unterordner pro Sprache:
/// vokabeln/<Sprache>/<Dateiname>.json
const VOKABEL_ORDNER: &str = "vokabeln";

/// Sprache 2 ist immer Deutsch.
const ZIELSPRACHE: &str = "Deutsch";

/// Mindestgewicht: Auch sicher beherrschte Vokabeln kommen ab und zu noch dran.
const MIN_GEWICHT: f64 = 0.05;

/// Zufallsfaktor: Jedes Gewicht wird bei jeder Auswahl zufällig um bis zu ±20 % verändert.
const ZUFALLSFAKTOR: f64 = 0.2;

/// Mit so vielen zufälligen Vokabeln wird begonnen, wenn noch nichts trainiert wurde.
const START_ANZAHL: usize = 20;

/// Serie (richtige Antworten in Folge), ab der neue Wörter kommen dürfen:
/// MIN_SERIE + Wortschatz / WOERTER_PRO_STUFE, höchstens MAX_SERIE.
const MIN_SERIE: u32 = 2;
const MAX_SERIE: u32 = 10;
const WOERTER_PRO_STUFE: usize = 15;

/// Wahrscheinlichkeit, dass bei erreichter Serie tatsächlich ein neues Wort kommt.
const NEUE_WOERTER_CHANCE: f64 = 0.25;

/// Blöcke-Modus: flachere Gewichte, damit auch sichere Wörter oft vorkommen.
const BLOCK_MIN_GEWICHT: f64 = 0.3;

/// Blöcke-Modus: Wörter, die lange nicht gefragt wurden, bekommen bis zu (1 + dieser Wert)-fach Gewicht.
const BLOCK_MAX_ALTER_BONUS: f64 = 3.0;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "Vokabeltrainer",
        options,
        Box::new(|_cc| Ok(Box::new(VokabelApp::default()))),
    )
}

// ---------- Datenstrukturen ----------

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

impl VokabelEintrag {
    /// `vor` = true: Sprache 1 → Sprache 2, sonst umgekehrt.
    fn frage(&self, vor: bool) -> &str {
        if vor { &self.word_lang1 } else { &self.word_lang2 }
    }

    fn antwort(&self, vor: bool) -> &str {
        if vor { &self.word_lang2 } else { &self.word_lang1 }
    }

    /// (Fragesprache, Antwortsprache)
    fn sprachen(&self, vor: bool) -> (&str, &str) {
        if vor {
            (&self.language1, &self.language2)
        } else {
            (&self.language2, &self.language1)
        }
    }
}

/// Eine geladene JSON-Datei mit ihren Vokabeln.
struct LernDatei {
    sprache: String, // Name des Sprachordners
    name: String,    // Dateiname ohne .json
    pfad: String,
    aktiv: bool,
    eintraege: Vec<VokabelEintrag>,
}

#[derive(PartialEq, Clone, Copy)]
enum Modus {
    Karteikarten,
    Eingabe,
    Auswahl,
    Bloecke,
    Dateien,
    Importieren,
}

#[derive(PartialEq, Clone, Copy)]
enum Richtung {
    Vor,      // Sprache 1 → Sprache 2
    Rueck,    // Sprache 2 → Sprache 1
    Gemischt,
}

/// Ergebnis eines Imports, damit die UI den Nutzer informieren kann.
pub struct ImportErgebnis {
    pub datei: String,
    pub anzahl: usize,   // neu hinzugefügte Vokabeln
    pub gesamt: usize,   // Vokabeln in der Datei nach dem Import
    pub angehaengt: bool,
    pub duplikate: Vec<String>,
    pub ungueltig: Vec<String>,
}

// ---------- Import ----------

fn ist_gueltiger_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

/// Entfernt ein "/" samt allem dahinter und die Leerzeichen davor.
/// "man / wir" → "man"
fn bereinige(wort: &str) -> &str {
    let teil = match wort.find('/') {
        Some(i) => &wort[..i],
        None => wort,
    };
    teil.trim()
}

/// Liest eine CSV-Datei (Trennzeichen `;`, erste Zeile = Kopfzeile, wird übersprungen).
/// Sprache 1 ist die angegebene Sprache, Sprache 2 immer Deutsch.
///
/// - `anhaengen == false`: legt `vokabeln/<sprache>/<file>.json` neu an (gibt es sie schon, Fehler).
/// - `anhaengen == true`: fügt die Vokabeln der bestehenden Datei `<file>.json` hinzu.
///   Statistik und IDs der vorhandenen Vokabeln bleiben unverändert.
///
/// Doppelte Wörter (gleiches Wort in Sprache 1, auch gegenüber bereits vorhandenen Einträgen)
/// werden entfernt, nur der erste Eintrag bleibt.
pub fn import_file(
    path: &str,
    sprache: &str,
    file: &str,
    anhaengen: bool,
) -> Result<ImportErgebnis, String> {
    if !ist_gueltiger_name(sprache) {
        return Err("Die Sprache darf nur Buchstaben, Zahlen, \"-\" und \"_\" enthalten.".to_owned());
    }
    if !ist_gueltiger_name(file) {
        return Err("Der Dateiname darf nur Buchstaben, Zahlen, \"-\" und \"_\" enthalten.".to_owned());
    }

    let ordner = format!("{VOKABEL_ORDNER}/{sprache}");
    let ziel = format!("{ordner}/{file}.json");
    let ziel_existiert = Path::new(&ziel).exists();

    // Bei "anhaengen" die bestehende Datei laden, sonst mit leerer Liste starten
    let mut eintraege: Vec<VokabelEintrag> = if anhaengen {
        if !ziel_existiert {
            return Err(format!("{ziel} existiert nicht."));
        }
        let text = fs::read_to_string(&ziel)
            .map_err(|e| format!("{ziel} konnte nicht gelesen werden: {e}"))?;
        serde_json::from_str(&text)
            .map_err(|e| format!("{ziel} ist keine gültige Vokabeldatei: {e}"))?
    } else {
        if ziel_existiert {
            return Err(format!(
                "{ziel} existiert bereits. Wähle einen anderen Namen oder füge die Vokabeln der bestehenden Datei hinzu."
            ));
        }
        Vec::new()
    };
    let bisherige_anzahl = eintraege.len();

    let content = fs::read_to_string(path)
        .map_err(|e| format!("Datei konnte nicht gelesen werden: {e}"))?;
    let content = content.trim_start_matches('\u{feff}'); // BOM entfernen

    // Leere Zeilen überspringen, Zeilennummern bleiben erhalten
    let mut lines = content
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());

    // Die erste Zeile ist die Kopfzeile (z. B. "Französisch;Deutsch") und wird übersprungen.
    lines.next().ok_or("Die Datei ist leer.")?;

    // Bereits vorhandene Wörter und IDs berücksichtigen
    let mut gesehen: HashSet<String> = eintraege
        .iter()
        .map(|e| e.word_lang1.to_lowercase())
        .collect();
    let mut ids: HashSet<String> = eintraege.iter().map(|e| e.id.clone()).collect();
    let mut duplikate: Vec<String> = Vec::new();
    let mut ungueltig: Vec<String> = Vec::new();

    for (idx, line) in lines {
        let nr = idx + 1;
        let teile: Vec<&str> = line.split(';').collect();
        let (w1, w2) = if teile.len() >= 2 {
            (bereinige(teile[0]), bereinige(teile[1]))
        } else {
            ("", "")
        };

        if w1.is_empty() || w2.is_empty() {
            ungueltig.push(format!("Zeile {nr}: \"{}\" (übersprungen)", line.trim()));
            continue;
        }
        if !gesehen.insert(w1.to_lowercase()) {
            duplikate.push(format!("Zeile {nr}: \"{w1}\" war doppelt und wurde entfernt"));
            continue;
        }

        // Neue, noch freie ID erzeugen
        let mut lfd = eintraege.len() + 1;
        let mut id = format!("{sprache}_{file}_{lfd}");
        while ids.contains(&id) {
            lfd += 1;
            id = format!("{sprache}_{file}_{lfd}");
        }
        ids.insert(id.clone());

        eintraege.push(VokabelEintrag {
            id,
            language1: sprache.to_owned(),
            language2: ZIELSPRACHE.to_owned(),
            word_lang1: w1.to_owned(),
            word_lang2: w2.to_owned(),
            attempts: 0,
            successes: 0,
            file: file.to_owned(),
        });
    }

    let neu_anzahl = eintraege.len() - bisherige_anzahl;
    if neu_anzahl == 0 {
        return Err(if anhaengen {
            format!(
                "Es gab keine neuen Vokabeln zum Hinzufügen ({} doppelt, {} ungültig).",
                duplikate.len(),
                ungueltig.len()
            )
        } else {
            "Die Datei enthält keine gültigen Vokabeln.".to_owned()
        });
    }

    let json = serde_json::to_string_pretty(&eintraege)
        .map_err(|e| format!("JSON-Fehler: {e}"))?;
    fs::create_dir_all(&ordner)
        .map_err(|e| format!("Ordner {ordner} konnte nicht erstellt werden: {e}"))?;
    fs::write(&ziel, json).map_err(|e| format!("Speichern fehlgeschlagen: {e}"))?;

    Ok(ImportErgebnis {
        datei: ziel,
        anzahl: neu_anzahl,
        gesamt: eintraege.len(),
        angehaengt: anhaengen,
        duplikate,
        ungueltig,
    })
}

// ---------- Laden und Speichern der Lerndateien ----------

/// Lädt alle gültigen Vokabeldateien aus `vokabeln/<Sprache>/*.json`.
/// Der Aktiv-Status bereits geladener Dateien bleibt erhalten.
fn lade_lerndateien(bisher: &[LernDatei]) -> Vec<LernDatei> {
    let mut ergebnis = Vec::new();
    let Ok(sprach_ordner) = fs::read_dir(VOKABEL_ORDNER) else {
        return ergebnis;
    };

    for sprach_eintrag in sprach_ordner.flatten() {
        let sprach_pfad = sprach_eintrag.path();
        if !sprach_pfad.is_dir() {
            continue;
        }
        let sprache = sprach_pfad
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_owned();
        let Ok(dateien) = fs::read_dir(&sprach_pfad) else {
            continue;
        };

        for datei in dateien.flatten() {
            let pfad = datei.path();
            if pfad.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&pfad) else {
                continue;
            };
            let Ok(eintraege) = serde_json::from_str::<Vec<VokabelEintrag>>(&text) else {
                continue; // keine Vokabeldatei
            };
            if eintraege.is_empty() {
                continue;
            }
            let name = pfad
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("?")
                .to_owned();
            let pfad_text = pfad.display().to_string();
            let aktiv = bisher
                .iter()
                .find(|d| d.pfad == pfad_text)
                .map(|d| d.aktiv)
                .unwrap_or(true);
            ergebnis.push(LernDatei {
                sprache: sprache.clone(),
                name,
                pfad: pfad_text,
                aktiv,
                eintraege,
            });
        }
    }

    ergebnis.sort_by(|a, b| (&a.sprache, &a.name).cmp(&(&b.sprache, &b.name)));
    ergebnis
}

fn speichere_datei(datei: &LernDatei) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&datei.eintraege)
        .map_err(|e| format!("JSON-Fehler: {e}"))?;
    fs::write(&datei.pfad, json)
        .map_err(|e| format!("Speichern von {} fehlgeschlagen: {e}", datei.pfad))
}

// ---------- Zufall ----------

/// Anzahl der Blöcke, wenn `anzahl` Wörter in Blöcke zu je `groesse` Wörtern aufgeteilt werden.
fn anzahl_bloecke(anzahl: usize, groesse: usize) -> usize {
    anzahl.div_ceil(groesse.max(1))
}

/// Serien-Limit für einen Wortschatz dieser Größe (2 bis 10 richtige Antworten in Folge).
fn limit_fuer(wortschatz: usize) -> u32 {
    (MIN_SERIE + (wortschatz / WOERTER_PRO_STUFE) as u32).min(MAX_SERIE)
}

/// Gewicht einer Vokabel anhand der Daten aus der JSON (attempts, successes).
/// Je höher das Gewicht, desto wahrscheinlicher wird die Vokabel gefragt.
///
/// Grundlage ist eine geglättete Fehlerquote (Laplace-Glättung):
///     fehlerquote = (Fehler + 1) / (Versuche + 2)
/// Dadurch starten neue Vokabeln bei 0,5, und wenige Versuche
/// machen die Quote noch nicht extrem. Das Quadrat sorgt dafür, dass
/// oft falsche Vokabeln deutlich häufiger drankommen als mittlere.
///
/// Beispiele: neu → 0,30 | 5/5 richtig → 0,07 | 5/10 richtig → 0,30 | 0/10 richtig → 0,89
fn gewicht(e: &VokabelEintrag) -> f64 {
    let versuche = e.attempts as f64;
    let fehler = e.attempts.saturating_sub(e.successes) as f64;
    let fehlerquote = (fehler + 1.0) / (versuche + 2.0);
    MIN_GEWICHT + fehlerquote * fehlerquote
}

/// Gewicht im Blöcke-Modus: Fehlerquote plus hohes Mindestgewicht (ohne Quadrat).
/// Schwierige Wörter kommen etwa 3-mal so oft wie sichere, aber keines wird selten.
fn gewicht_block(e: &VokabelEintrag) -> f64 {
    let versuche = e.attempts as f64;
    let fehler = e.attempts.saturating_sub(e.successes) as f64;
    let fehlerquote = (fehler + 1.0) / (versuche + 2.0);
    BLOCK_MIN_GEWICHT + fehlerquote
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

    /// Zufallszahl im Bereich [0, 1)
    fn float(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Vergleicht ohne Groß-/Kleinschreibung. Enthält die Lösung noch ein "/"
/// (ältere Dateien), zählt jede der Varianten als richtig.
fn ist_richtig(eingabe: &str, antwort: &str) -> bool {
    let e = eingabe.trim().to_lowercase();
    !e.is_empty() && antwort.split('/').any(|a| a.trim().to_lowercase() == e)
}

// ---------- App ----------

struct VokabelApp {
    dateien: Vec<LernDatei>,
    modus: Modus,
    richtung: Richtung,
    rng: Rng,

    // aktuelle Frage: (Index der Datei, Index des Eintrags)
    aktuell: Option<(usize, usize)>,
    vorwaerts: bool, // true: Sprache 1 → Sprache 2
    aufgedeckt: bool,
    eingabe: String,
    ergebnis: Option<bool>,
    optionen: Vec<String>,
    richtig_idx: usize,
    gewaehlt: Option<usize>,
    fokus: bool,

    // Statistik dieser Sitzung
    richtig: u32,
    falsch: u32,
    speicher_fehler: Option<String>,

    // Lernfortschritt dieser Sitzung (steht nicht in der JSON)
    streak: u32,                  // richtige Antworten in Folge
    freigegeben: HashSet<String>, // neue Wörter, die schon ins Training aufgenommen wurden
    reset_abfrage: bool, // Sicherheitsabfrage für "alles zurücksetzen" offen?

    // Blöcke-Modus
    block_groesse: usize,                         // Wörter pro Block
    bloecke_gewaehlt: HashSet<(String, usize)>,   // (Dateipfad, Blocknummer)
    block_abfrage: Modus,                         // Karteikarten / Eingabe / Auswahl
    frage_nr: u64,                                // Zähler der gestellten Fragen (Sitzung)
    zuletzt_gefragt: HashMap<String, u64>,        // Vokabel-Schlüssel → Nummer der letzten Frage

    // Import
    import_pfad: String,
    import_sprache: String,
    import_name: String,
    import_anhaengen: bool,
    import_ziel: String,
    import_meldung: Option<Result<ImportErgebnis, String>>,
}

impl Default for VokabelApp {
    fn default() -> Self {
        let dateien = lade_lerndateien(&[]);
        let modus = if dateien.is_empty() {
            Modus::Importieren // noch nichts da → direkt zum Import
        } else {
            Modus::Karteikarten
        };
        let mut app = Self {
            dateien,
            modus,
            richtung: Richtung::Vor,
            rng: Rng::new(),
            aktuell: None,
            vorwaerts: true,
            aufgedeckt: false,
            eingabe: String::new(),
            ergebnis: None,
            optionen: Vec::new(),
            richtig_idx: 0,
            gewaehlt: None,
            fokus: true,
            richtig: 0,
            falsch: 0,
            speicher_fehler: None,
            streak: 0,
            freigegeben: HashSet::new(),
            reset_abfrage: false,
            block_groesse: 10,
            bloecke_gewaehlt: HashSet::new(),
            block_abfrage: Modus::Eingabe,
            frage_nr: 0,
            zuletzt_gefragt: HashMap::new(),
            import_pfad: String::new(),
            import_sprache: String::new(),
            import_name: String::new(),
            import_anhaengen: false,
            import_ziel: String::new(),
            import_meldung: None,
        };
        app.neue_frage();
        app
    }
}

impl VokabelApp {
    fn lade_dateien(&mut self) {
        self.dateien = lade_lerndateien(&self.dateien);
        self.neue_frage();
    }

    /// Alle Vokabeln, die gerade abgefragt werden dürfen, als (Datei-Index, Eintrag-Index).
    /// Normal: alle Vokabeln der angehakten Dateien.
    /// Im Blöcke-Modus: nur die Vokabeln der ausgewählten Blöcke.
    fn pool(&self) -> Vec<(usize, usize)> {
        let mut pool = Vec::new();
        if self.modus == Modus::Bloecke {
            let groesse = self.block_groesse.max(1);
            for (d, datei) in self.dateien.iter().enumerate() {
                let n = datei.eintraege.len();
                for b in 0..anzahl_bloecke(n, groesse) {
                    if self.bloecke_gewaehlt.contains(&(datei.pfad.clone(), b)) {
                        let von = b * groesse;
                        let bis = ((b + 1) * groesse).min(n);
                        for e in von..bis {
                            pool.push((d, e));
                        }
                    }
                }
            }
        } else {
            for (d, datei) in self.dateien.iter().enumerate() {
                if datei.aktiv {
                    for e in 0..datei.eintraege.len() {
                        pool.push((d, e));
                    }
                }
            }
        }
        pool
    }

    /// Die Abfrageart, die gerade gilt (im Blöcke-Modus die dort gewählte).
    fn abfrage_modus(&self) -> Modus {
        if self.modus == Modus::Bloecke {
            self.block_abfrage
        } else {
            self.modus
        }
    }

    fn aktueller_eintrag(&self) -> Option<&VokabelEintrag> {
        let (d, e) = self.aktuell?;
        self.dateien.get(d)?.eintraege.get(e)
    }

    /// Sprachnamen für die Richtungs-Knöpfe (aus der ersten aktiven Datei).
    fn sprach_namen(&self) -> (String, String) {
        for datei in &self.dateien {
            if datei.aktiv {
                if let Some(e) = datei.eintraege.first() {
                    return (e.language1.clone(), e.language2.clone());
                }
            }
        }
        ("Sprache 1".to_owned(), ZIELSPRACHE.to_owned())
    }

    /// Eindeutiger Schlüssel einer Vokabel (Dateipfad + ID).
    fn eintrag_key(&self, (d, e): (usize, usize)) -> String {
        format!("{}|{}", self.dateien[d].pfad, self.dateien[d].eintraege[e].id)
    }

    /// "Aktiv" = gehört schon zum Wortschatz: wurde schon versucht
    /// oder als neues Wort ins Training aufgenommen.
    fn ist_aktiv(&self, p: (usize, usize)) -> bool {
        // Blöcke-Modus: Die Auswahl der Blöcke ersetzt die Serien-Schranke,
        // alle Wörter der gewählten Blöcke sind sofort im Wortschatz.
        if self.modus == Modus::Bloecke {
            return true;
        }
        self.dateien[p.0].eintraege[p.1].attempts > 0
            || (!self.freigegeben.is_empty() && self.freigegeben.contains(&self.eintrag_key(p)))
    }

    /// (Wortschatz, Gesamtzahl): Wörter im Wortschatz und alle Wörter der angehakten Dateien.
    fn wortschatz_groesse(&self) -> (usize, usize) {
        let pool = self.pool();
        let aktiv = pool.iter().filter(|&&p| self.ist_aktiv(p)).count();
        (aktiv, pool.len())
    }

    /// Wie viele richtige Antworten in Folge nötig sind, bevor neue Wörter kommen dürfen.
    /// Je größer der Wortschatz, desto länger die Serie.
    fn streak_limit(&self) -> u32 {
        limit_fuer(self.wortschatz_groesse().0)
    }

    /// Setzt den gesamten Fortschritt zurück: attempts und successes aller geladenen Dateien
    /// (auch nicht angehakter) werden auf 0 gesetzt und gespeichert. Außerdem werden
    /// Serie, aufgenommene neue Wörter und die Sitzungsstatistik gelöscht.
    fn alles_zuruecksetzen(&mut self) {
        let mut fehler: Option<String> = None;
        for datei in self.dateien.iter_mut() {
            for e in datei.eintraege.iter_mut() {
                e.attempts = 0;
                e.successes = 0;
            }
            if let Err(msg) = speichere_datei(datei) {
                fehler = Some(msg);
            }
        }
        self.speicher_fehler = fehler;
        self.freigegeben.clear();
        self.streak = 0;
        self.richtig = 0;
        self.falsch = 0;
        self.neue_frage();
    }

    /// Nimmt per Knopfdruck bis zu `anzahl` zufällige neue Wörter in den Wortschatz auf.
    fn neue_woerter_aufnehmen(&mut self, anzahl: usize) {
        let mut neue: Vec<(usize, usize)> = self
            .pool()
            .into_iter()
            .filter(|&p| !self.ist_aktiv(p))
            .collect();
        let n = neue.len().min(anzahl);
        for i in 0..n {
            let j = i + self.rng.below(neue.len() - i);
            neue.swap(i, j);
            let key = self.eintrag_key(neue[i]);
            self.freigegeben.insert(key);
        }
    }

    /// Wählt die nächste Vokabel:
    /// 1. Wurde noch nichts trainiert, werden zufällig START_ANZAHL Vokabeln ausgewählt.
    /// 2. Neue Wörter (ohne Versuch) kommen nur, wenn die Serie das Limit erreicht hat,
    ///    und dann nur mit 25 % Wahrscheinlichkeit pro Frage (auch bei längeren Serien).
    /// 3. Sonst wird gewichtet aus dem Wortschatz gewählt: viele Fehler → öfter,
    ///    viele richtige Antworten → seltener.
    fn waehle_naechste(&mut self, pool: &[(usize, usize)]) -> (usize, usize) {
        // 1) Noch nichts trainiert → zufällige Startmenge freigeben
        if !pool.iter().any(|&p| self.ist_aktiv(p)) {
            let mut kopie = pool.to_vec();
            let n = kopie.len().min(START_ANZAHL);
            for i in 0..n {
                let j = i + self.rng.below(kopie.len() - i);
                kopie.swap(i, j);
                let key = self.eintrag_key(kopie[i]);
                self.freigegeben.insert(key);
            }
        }

        let aktive_alle: Vec<(usize, usize)> = pool
            .iter()
            .copied()
            .filter(|&p| self.ist_aktiv(p))
            .collect();
        let neue: Vec<(usize, usize)> = pool
            .iter()
            .copied()
            .filter(|&p| !self.ist_aktiv(p))
            .collect();

        // 2) Neues Wort? Nur bei erreichter Serie und mit 25 % Wahrscheinlichkeit
        if !neue.is_empty()
            && self.streak >= self.streak_limit()
            && self.rng.float() < NEUE_WOERTER_CHANCE
        {
            let wort = neue[self.rng.below(neue.len())];
            let key = self.eintrag_key(wort);
            self.freigegeben.insert(key);
            return wort;
        }

        // 3) Gewichtete Auswahl unter den aktiven Wörtern (ohne direkte Wiederholung)
        let mut kandidaten: Vec<(usize, usize)> = aktive_alle
            .iter()
            .copied()
            .filter(|p| Some(*p) != self.aktuell)
            .collect();
        if kandidaten.is_empty() {
            kandidaten = aktive_alle;
        }
        if kandidaten.is_empty() {
            return pool[self.rng.below(pool.len())]; // sollte nicht vorkommen
        }

        // Gewichte mit kleinem Zufallsfaktor berechnen
        let mut gewichte: Vec<f64> = Vec::with_capacity(kandidaten.len());
        let block = self.modus == Modus::Bloecke;
        let n = pool.len().max(1) as f64;
        for &(d, e) in &kandidaten {
            let mut g = if block {
                gewicht_block(&self.dateien[d].eintraege[e])
            } else {
                gewicht(&self.dateien[d].eintraege[e])
            };
            if block {
                // Je länger ein Wort nicht dran war (gemessen in Fragen, relativ zur
                // Poolgröße), desto größer das Gewicht. So kommen wirklich alle Wörter dran.
                let key = self.eintrag_key((d, e));
                let zuletzt = self.zuletzt_gefragt.get(&key).copied().unwrap_or(0);
                let alter = self.frage_nr.saturating_sub(zuletzt) as f64;
                g *= 1.0 + (alter / n).min(BLOCK_MAX_ALTER_BONUS);
            }
            let faktor = 1.0 + ZUFALLSFAKTOR * (2.0 * self.rng.float() - 1.0);
            gewichte.push(g * faktor);
        }

        // "Roulette-Rad": zufälligen Punkt auf der Gewichtssumme ziehen
        let summe: f64 = gewichte.iter().sum();
        let mut ziel = self.rng.float() * summe;
        for (i, g) in gewichte.iter().enumerate() {
            if ziel < *g {
                return kandidaten[i];
            }
            ziel -= *g;
        }
        kandidaten[kandidaten.len() - 1]
    }

    fn neue_frage(&mut self) {
        self.aufgedeckt = false;
        self.eingabe.clear();
        self.ergebnis = None;
        self.gewaehlt = None;
        self.optionen.clear();
        self.fokus = true;

        let pool = self.pool();
        if pool.is_empty() {
            self.aktuell = None;
            return;
        }

        let neu = self.waehle_naechste(&pool);
        self.aktuell = Some(neu);
        self.frage_nr += 1;
        let key = self.eintrag_key(neu);
        self.zuletzt_gefragt.insert(key, self.frage_nr);

        self.vorwaerts = match self.richtung {
            Richtung::Vor => true,
            Richtung::Rueck => false,
            Richtung::Gemischt => self.rng.below(2) == 0,
        };

        if self.abfrage_modus() == Modus::Auswahl {
            self.baue_optionen(&pool);
        }
    }

    fn baue_optionen(&mut self, pool: &[(usize, usize)]) {
        let Some(cur) = self.aktuell else {
            return;
        };
        let vor = self.vorwaerts;
        let (richtige, antwort_sprache) = {
            let e = &self.dateien[cur.0].eintraege[cur.1];
            (e.antwort(vor).to_owned(), e.sprachen(vor).1.to_owned())
        };

        // Falsche Antworten sammeln (gleiche Sprache, ohne Duplikate)
        let mut kandidaten: Vec<String> = Vec::new();
        for &(d, e) in pool {
            if (d, e) == cur {
                continue;
            }
            let eintrag = &self.dateien[d].eintraege[e];
            if eintrag.sprachen(vor).1 != antwort_sprache {
                continue;
            }
            let a = eintrag.antwort(vor);
            if a != richtige && !kandidaten.iter().any(|k| k == a) {
                kandidaten.push(a.to_owned());
            }
        }

        // Ist der Pool zu klein (z. B. kleiner Block), mit Wörtern aus allen Dateien auffüllen
        if kandidaten.len() < 3 {
            for (d, datei) in self.dateien.iter().enumerate() {
                for (e, eintrag) in datei.eintraege.iter().enumerate() {
                    if (d, e) == cur || eintrag.sprachen(vor).1 != antwort_sprache {
                        continue;
                    }
                    let a = eintrag.antwort(vor);
                    if a != richtige && !kandidaten.iter().any(|k| k == a) {
                        kandidaten.push(a.to_owned());
                    }
                }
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

    /// Zählt den Versuch (und ggf. den Erfolg) und speichert die JSON-Datei.
    fn bewerten(&mut self, korrekt: bool) {
        if korrekt {
            self.richtig += 1;
            self.streak += 1;
        } else {
            self.falsch += 1;
            self.streak = 0;
        }

        if let Some((d, e)) = self.aktuell {
            if let Some(datei) = self.dateien.get_mut(d) {
                if let Some(eintrag) = datei.eintraege.get_mut(e) {
                    eintrag.attempts += 1;
                    if korrekt {
                        eintrag.successes += 1;
                    }
                }
                self.speicher_fehler = speichere_datei(datei).err();
            }
        }
    }

    // ---------- UI-Teile ----------

    fn ui_frage(&self, ui: &mut egui::Ui, e: &VokabelEintrag) {
        let (von, nach) = e.sprachen(self.vorwaerts);
        ui.label(format!("{von} → {nach}"));
        ui.add_space(8.0);
        ui.label(RichText::new(e.frage(self.vorwaerts)).size(36.0).strong());
        if self.ergebnis.is_none() && self.gewaehlt.is_none() {
            if e.attempts == 0 {
                ui.small("Neue Vokabel");
            } else {
                ui.small(format!(
                    "Bisher: {} von {} Versuchen richtig",
                    e.successes, e.attempts
                ));
            }
        }
        ui.add_space(8.0);
    }

    /// Zeigt die bisherigen Versuchszahlen der aktuellen Vokabel.
    /// Wird nach dem Bewerten aufgerufen, die Zahlen enthalten also den gerade gezählten Versuch.
    fn ui_statistik(&self, ui: &mut egui::Ui) {
        if let Some(e) = self.aktueller_eintrag() {
            let falsch = e.attempts.saturating_sub(e.successes);
            let prozent = if e.attempts > 0 {
                e.successes as f64 / e.attempts as f64 * 100.0
            } else {
                0.0
            };
            ui.label(format!(
                "Bisherige Versuche: {}  ·  richtig: {}  ·  falsch: {}  ({:.0} % richtig)",
                e.attempts, e.successes, falsch, prozent
            ));
        }
    }

    fn ui_karteikarten(&mut self, ui: &mut egui::Ui, e: &VokabelEintrag) {
        let antwort = e.antwort(self.vorwaerts).to_owned();

        egui::Frame::group(ui.style())
            .inner_margin(20.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                self.ui_frage(ui, e);
                ui.separator();

                if self.aufgedeckt {
                    ui.label(
                        RichText::new(antwort.as_str())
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
        } else if let Some(ok) = self.ergebnis {
            if ok {
                ui.colored_label(Color32::GREEN, "✔ Als gewusst gewertet");
            } else {
                ui.colored_label(Color32::RED, "✘ Als nicht gewusst gewertet");
            }
            self.ui_statistik(ui);
            ui.add_space(6.0);
            if ui.button("Weiter").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.neue_frage();
            }
        } else {
            ui.horizontal(|ui| {
                if ui.button("✔ Gewusst").clicked() {
                    self.bewerten(true);
                    self.ergebnis = Some(true);
                }
                if ui.button("✘ Nicht gewusst").clicked() {
                    self.bewerten(false);
                    self.ergebnis = Some(false);
                }
            });
        }
    }

    fn ui_eingabe(&mut self, ui: &mut egui::Ui, e: &VokabelEintrag) {
        let antwort = e.antwort(self.vorwaerts).to_owned();
        self.ui_frage(ui, e);

        let offen = self.ergebnis.is_none();
        let antwort_feld = ui.add_enabled(
            offen,
            egui::TextEdit::singleline(&mut self.eingabe)
                .hint_text("Übersetzung eingeben …")
                .font(egui::FontId::proportional(28.0))
                .desired_width(ui.available_width()),
        );

        if offen {
            if self.fokus {
                antwort_feld.request_focus();
                self.fokus = false;
            }
            let enter = antwort_feld.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(10.0);
            if ui.button("Prüfen").clicked() || enter {
                let ok = ist_richtig(&self.eingabe, &antwort);
                self.ergebnis = Some(ok);
                self.bewerten(ok);
            }
        } else {
            ui.add_space(10.0);
            if self.ergebnis == Some(true) {
                ui.colored_label(Color32::GREEN, "✔ Richtig!");
            } else {
                ui.colored_label(Color32::RED, format!("✘ Falsch. Richtig wäre: {antwort}"));
            }
            self.ui_statistik(ui);
            ui.add_space(6.0);
            if ui.button("Weiter").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.neue_frage();
            }
        }
    }

    fn ui_auswahl(&mut self, ui: &mut egui::Ui, e: &VokabelEintrag) {
        self.ui_frage(ui, e);

        if self.optionen.len() < 4 {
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
            self.ui_statistik(ui);
            if ui.button("Weiter").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.neue_frage();
            }
        }
    }

    fn ui_bloecke(&mut self, ui: &mut egui::Ui) {
        let mut geaendert = false;
        let alte_abfrage = self.block_abfrage;

        ui.horizontal(|ui| {
            ui.label("Wörter pro Block:");
            if ui
                .add(egui::DragValue::new(&mut self.block_groesse).range(1..=500))
                .changed()
            {
                self.bloecke_gewaehlt.clear(); // Blockgrenzen ändern sich → Auswahl zurücksetzen
                geaendert = true;
            }
            ui.add_space(12.0);
            ui.label("Abfrageart:");
            ui.selectable_value(&mut self.block_abfrage, Modus::Karteikarten, "Karteikarten");
            ui.selectable_value(&mut self.block_abfrage, Modus::Eingabe, "Eingabe");
            ui.selectable_value(&mut self.block_abfrage, Modus::Auswahl, "Multiple Choice");
        });
        if alte_abfrage != self.block_abfrage {
            geaendert = true;
        }

        let groesse = self.block_groesse.max(1);
        egui::CollapsingHeader::new("Blöcke auswählen")
            .default_open(true)
            .show(ui, |ui| {
                if self.dateien.is_empty() {
                    ui.label("Noch keine Dateien. Importiere zuerst eine CSV-Datei.");
                    return;
                }
                ui.small("Die Blöcke entstehen aus der Reihenfolge der Wörter in der Datei. Die Häkchen im Tab „Dateien“ gelten hier nicht.");
                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    for datei in &self.dateien {
                        let n = datei.eintraege.len();
                        let anzahl = anzahl_bloecke(n, groesse);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} / {} ({} Blöcke)",
                                    datei.sprache, datei.name, anzahl
                                ))
                                .strong(),
                            );
                            if ui.small_button("Alle").clicked() {
                                for b in 0..anzahl {
                                    self.bloecke_gewaehlt.insert((datei.pfad.clone(), b));
                                }
                                geaendert = true;
                            }
                            if ui.small_button("Keine").clicked() {
                                for b in 0..anzahl {
                                    self.bloecke_gewaehlt.remove(&(datei.pfad.clone(), b));
                                }
                                geaendert = true;
                            }
                        });

                        ui.horizontal_wrapped(|ui| {
                            for b in 0..anzahl {
                                let von = b * groesse;
                                let bis = ((b + 1) * groesse).min(n);
                                let versuche: u32 =
                                    datei.eintraege[von..bis].iter().map(|e| e.attempts).sum();
                                let erfolge: u32 =
                                    datei.eintraege[von..bis].iter().map(|e| e.successes).sum();

                                let mut gewaehlt =
                                    self.bloecke_gewaehlt.contains(&(datei.pfad.clone(), b));
                                let prozent = if versuche > 0 {
                                    erfolge as f64 / versuche as f64 * 100.0
                                } else {
                                    0.0
                                };
                                let antwort = ui
                                    .checkbox(
                                        &mut gewaehlt,
                                        format!(
                                            "{}: {}–{}  ({}/{})",
                                            b + 1,
                                            von + 1,
                                            bis,
                                            erfolge,
                                            versuche
                                        ),
                                    )
                                    .on_hover_text(format!(
                                        "Wörter {}–{}\nrichtige Antworten / Versuche: {}/{} ({:.0} %)",
                                        von + 1,
                                        bis,
                                        erfolge,
                                        versuche,
                                        prozent
                                    ));
                                if antwort.changed() {
                                    if gewaehlt {
                                        self.bloecke_gewaehlt.insert((datei.pfad.clone(), b));
                                    } else {
                                        self.bloecke_gewaehlt.remove(&(datei.pfad.clone(), b));
                                    }
                                    geaendert = true;
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }
                });
            });

        if geaendert {
            self.neue_frage();
        }
    }

    fn ui_dateien(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("{} Vokabeldateien gefunden", self.dateien.len()));
            if ui.button("Neu laden").clicked() {
                self.lade_dateien();
            }
        });
        ui.small(format!(
            "Geladen werden alle gültigen .json-Dateien aus dem Ordner \"{VOKABEL_ORDNER}\" (ein Unterordner pro Sprache). Gelernt wird mit den angehakten Dateien."
        ));
        ui.separator();

        if self.dateien.is_empty() {
            ui.label("Noch keine Dateien. Importiere eine CSV-Datei im Tab „Importieren“.");
            return;
        }

        // Gesamten Fortschritt zurücksetzen (mit Sicherheitsabfrage)
        if self.reset_abfrage {
            ui.horizontal(|ui| {
                ui.colored_label(
                    Color32::YELLOW,
                    "Wirklich den gesamten Fortschritt aller Dateien löschen?",
                );
                if ui.button("Ja, alles zurücksetzen").clicked() {
                    self.alles_zuruecksetzen();
                    self.reset_abfrage = false;
                }
                if ui.button("Abbrechen").clicked() {
                    self.reset_abfrage = false;
                }
            });
        } else if ui.button("Gesamten Fortschritt zurücksetzen").clicked() {
            self.reset_abfrage = true;
        }
        ui.separator();

        let mut geaendert = false;
        let mut zuruecksetzen: Option<usize> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut letzte_sprache = String::new();

            for (i, datei) in self.dateien.iter_mut().enumerate() {
                if datei.sprache != letzte_sprache {
                    ui.add_space(6.0);
                    ui.label(RichText::new(datei.sprache.as_str()).strong().size(18.0));
                    letzte_sprache = datei.sprache.clone();
                }

                let versuche: u32 = datei.eintraege.iter().map(|e| e.attempts).sum();
                let erfolge: u32 = datei.eintraege.iter().map(|e| e.successes).sum();

                ui.horizontal(|ui| {
                    if ui.checkbox(&mut datei.aktiv, datei.name.clone()).changed() {
                        geaendert = true;
                    }
                    ui.label(format!(
                        "({} Vokabeln, {erfolge}/{versuche} richtig)",
                        datei.eintraege.len()
                    ));
                    if ui.small_button("Statistik zurücksetzen").clicked() {
                        zuruecksetzen = Some(i);
                    }
                });
            }
        });

        if let Some(i) = zuruecksetzen {
            let datei = &mut self.dateien[i];
            for e in datei.eintraege.iter_mut() {
                e.attempts = 0;
                e.successes = 0;
            }
            self.speicher_fehler = speichere_datei(datei).err();
        }
        if geaendert {
            self.neue_frage();
        }
    }

    fn ui_importieren(&mut self, ui: &mut egui::Ui) {
        ui.label("Vokabeldatei (CSV) importieren:");
        ui.small("Format: erste Zeile = Kopfzeile (wird übersprungen), danach pro Zeile Wort;Deutsch. Ein \"/\" samt allem dahinter wird entfernt.");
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
            ui.label("Sprache:");
            ui.text_edit_singleline(&mut self.import_sprache);
        });

        // Bereits vorhandene Sprachen zum schnellen Auswählen
        let mut vorhandene: Vec<String> = self.dateien.iter().map(|d| d.sprache.clone()).collect();
        vorhandene.sort();
        vorhandene.dedup();
        if !vorhandene.is_empty() {
            ui.horizontal(|ui| {
                ui.small("Vorhanden:");
                for s in &vorhandene {
                    if ui.small_button(s.as_str()).clicked() {
                        self.import_sprache = s.clone();
                    }
                }
            });
        }
        ui.small(format!("Die Zielsprache ist immer {ZIELSPRACHE}."));

        // Neue Datei anlegen oder an bestehende anhängen?
        let sprache_aktuell = self.import_sprache.trim().to_owned();
        let bestehende: Vec<String> = self
            .dateien
            .iter()
            .filter(|d| d.sprache == sprache_aktuell)
            .map(|d| d.name.clone())
            .collect();

        ui.add_space(6.0);
        ui.label("Wohin sollen die Vokabeln?");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.import_anhaengen, false, "Neue Datei anlegen");
            ui.selectable_value(&mut self.import_anhaengen, true, "Zu bestehender Datei hinzufügen");
        });

        if self.import_anhaengen {
            if bestehende.is_empty() {
                ui.colored_label(
                    Color32::YELLOW,
                    "Für diese Sprache gibt es noch keine Datei. Prüfe die Sprache oder lege eine neue Datei an.",
                );
            } else {
                if !bestehende.contains(&self.import_ziel) {
                    self.import_ziel = bestehende[0].clone();
                }
                egui::ComboBox::from_label("Bestehende Datei")
                    .selected_text(self.import_ziel.clone())
                    .show_ui(ui, |ui| {
                        for name in &bestehende {
                            ui.selectable_value(&mut self.import_ziel, name.clone(), name.as_str());
                        }
                    });
                ui.small("Statistik und Vokabeln der Datei bleiben erhalten, doppelte Wörter werden nicht hinzugefügt.");
            }
        } else {
            ui.horizontal(|ui| {
                ui.label("Dateiname:");
                ui.text_edit_singleline(&mut self.import_name);
            });
            ui.small(format!(
                "Wird gespeichert als {VOKABEL_ORDNER}/<Sprache>/<Dateiname>.json"
            ));
        }

        ui.add_space(8.0);
        if ui.button("Importieren").clicked() {
            let pfad = self.import_pfad.trim();
            let sprache = self.import_sprache.trim();
            let name = if self.import_anhaengen {
                self.import_ziel.trim()
            } else {
                self.import_name.trim()
            };

            let ergebnis = if pfad.is_empty() || sprache.is_empty() || name.is_empty() {
                Err("Bitte Datei, Sprache und Dateiname bzw. Zieldatei angeben.".to_owned())
            } else {
                import_file(pfad, sprache, name, self.import_anhaengen)
            };
            let ok = ergebnis.is_ok();
            self.import_meldung = Some(ergebnis);
            if ok {
                self.lade_dateien(); // neue Vokabeln sofort zum Lernen verfügbar machen
            }
        }

        ui.add_space(6.0);
        egui::ScrollArea::vertical().show(ui, |ui| match &self.import_meldung {
            Some(Ok(erg)) => {
                let text = if erg.angehaengt {
                    format!(
                        "✔ {} neue Vokabeln zu {} hinzugefügt (jetzt {} insgesamt)",
                        erg.anzahl, erg.datei, erg.gesamt
                    )
                } else {
                    format!("✔ {} Vokabeln gespeichert in {}", erg.anzahl, erg.datei)
                };
                ui.colored_label(Color32::GREEN, text);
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
                ui.selectable_value(&mut self.modus, Modus::Bloecke, "Blöcke");
                ui.selectable_value(&mut self.modus, Modus::Dateien, "Dateien");
                ui.selectable_value(&mut self.modus, Modus::Importieren, "Importieren");
            });
            if alter_modus != self.modus {
                self.neue_frage();
            }

            // Richtung + Statistik (nur beim Lernen)
            if !matches!(self.modus, Modus::Dateien | Modus::Importieren) {
                let (s1, s2) = self.sprach_namen();
                let alte_richtung = self.richtung;
                ui.horizontal(|ui| {
                    ui.label("Richtung:");
                    ui.selectable_value(&mut self.richtung, Richtung::Vor, format!("{s1} → {s2}"));
                    ui.selectable_value(&mut self.richtung, Richtung::Rueck, format!("{s2} → {s1}"));
                    ui.selectable_value(&mut self.richtung, Richtung::Gemischt, "Gemischt");
                });
                if alte_richtung != self.richtung {
                    self.neue_frage();
                }

                let (wortschatz, gesamt) = self.wortschatz_groesse();
                let serien_limit = limit_fuer(wortschatz);
                let serie_text = if self.modus == Modus::Bloecke {
                    format!("Serie: {}", self.streak)
                } else {
                    format!("Serie: {} (neue Wörter ab {})", self.streak, serien_limit)
                };
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "Diese Sitzung: ✔ {}   ✘ {}   |   {}",
                        self.richtig, self.falsch, serie_text
                    ));
                    if ui.small_button("Zurücksetzen").clicked() {
                        self.richtig = 0;
                        self.falsch = 0;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Wortschatz: {wortschatz} von {gesamt} Wörtern"))
                            .strong(),
                    );
                    let noch_neue = gesamt > wortschatz;
                    if ui
                        .add_enabled(noch_neue, egui::Button::new("+5 neue Wörter").small())
                        .clicked()
                    {
                        self.neue_woerter_aufnehmen(5);
                    }
                });
            }

            if let Some(fehler) = &self.speicher_fehler {
                ui.colored_label(Color32::RED, format!("✘ {fehler}"));
            }

            ui.separator();

            if self.modus == Modus::Bloecke {
                self.ui_bloecke(ui);
                ui.separator();
            }

            match self.modus {
                Modus::Dateien => self.ui_dateien(ui),
                Modus::Importieren => self.ui_importieren(ui),
                _ => match self.aktueller_eintrag().cloned() {
                    None => {
                        if self.modus == Modus::Bloecke {
                            ui.label("Wähle oben mindestens einen Block aus.");
                        } else {
                            ui.label("Keine Vokabeln aktiv. Importiere eine Datei oder hake im Tab „Dateien“ eine an.");
                        }
                    }
                    Some(e) => match self.abfrage_modus() {
                        Modus::Karteikarten => self.ui_karteikarten(ui, &e),
                        Modus::Eingabe => self.ui_eingabe(ui, &e),
                        Modus::Auswahl => self.ui_auswahl(ui, &e),
                        _ => {}
                    },
                },
            }
        });
    }
}