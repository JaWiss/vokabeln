use std::fs;

pub fn import_file(path: &str, level: &str) -> std::io::Result<String> {
    let content = fs::read_to_string(path)?;
    let new_file_name = format!("level{}.json", level);
    fs::write(&new_file_name, content)?;
    Ok(new_file_name)
}