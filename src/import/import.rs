use std::fs;

pub fn importFile(path: string, level: string) {
    let content: string = fs::read_to_string(path)?;
    let mut newFileName: String = String::from("level");
    newFileName.push_str(level);
    newFileName.push_str(".json");
    fs::write(newFileName);
}