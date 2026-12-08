use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "Mein erstes GUI",
        options,
        Box::new(|_cc| Ok(Box::new(MeineApp::default()))),
    )
}

struct MeineApp {
    name: String,
    zaehler: u32,
}

impl Default for MeineApp {
    fn default() -> Self {
        Self {
            name: "Welt".to_owned(),
            zaehler: 0,
        }
    }
}

impl eframe::App for MeineApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Hallo!");
            ui.horizontal(|ui| {
                ui.label("Name:");
                ui.text_edit_singleline(&mut self.name);
            });
            if ui.button("Klick mich").clicked() {
                self.zaehler += 1;
            }
            ui.label(format!("Hallo {}, Klicks: {}", self.name, self.zaehler));
        });
    }
}