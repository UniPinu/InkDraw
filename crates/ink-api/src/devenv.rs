//! Development convenience: load `KEY=value` lines from a gitignored
//! `.env.local` (or the file named by `INK_ENV_FILE`) before anything else
//! runs. Variables already set in the environment win. Production sets real
//! environment variables from its secret store and has no such file.

pub fn load() {
    let path = std::env::var("INK_ENV_FILE").unwrap_or_else(|_| ".env.local".into());
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let mut n = 0;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim().trim_matches('"'));
        if !k.is_empty() && std::env::var_os(k).is_none() {
            // Called first thing in main, before any other thread exists.
            std::env::set_var(k, v);
            n += 1;
        }
    }
    eprintln!("loaded {n} setting(s) from {path}");
}
