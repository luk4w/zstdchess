mod buckets;
mod config;
mod eval;
mod games;
mod pgn;
mod phase;
mod source;

use clap::Parser;
use indicatif::{ProgressBar, ProgressStyle};
use reqwest::blocking::Client;
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "ZstdChess",
    version = "1.0",
    about = "Chess dataset sampler for zstd streams (PGN games or position evaluations)"
)]
struct Args {
    /// Arquivo JSON com a configuração da amostragem (procurado primeiro ao lado do executável).
    #[arg(short, long, default_value = "config.json")]
    config: String,
}

/// `config.json` sem caminho explícito: prefere o que está ao lado do executável.
fn config_path(arg: &str) -> String {
    if arg == "config.json" {
        if let Ok(exe) = std::env::current_exe() {
            let candidate: PathBuf = exe.with_file_name("config.json");
            if candidate.exists() {
                return candidate.to_string_lossy().to_string();
            }
        }
    }
    arg.to_string()
}

/// O único campo comum às duas configurações, lido antes para abrir as fontes.
#[derive(Deserialize)]
struct Sources {
    zstd_database: Vec<String>,
}

pub fn spinner() -> ProgressBar {
    let spinner = ProgressBar::new_spinner();
    spinner.set_style(ProgressStyle::with_template("{spinner:.green} {msg}").unwrap());
    spinner
}

pub fn write_summary(base_out: &str, summary: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("\n{}", summary);
    fs::write(format!("{}/summary.txt", base_out), summary)?;
    println!("Summary saved to {}/summary.txt", base_out);
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let path = config_path(&args.config);
    println!("Loading config from {}...", path);
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read config file ({}): {}", path, e))?;
    let Sources {
        zstd_database: mut urls,
    } = serde_json::from_str(&text).map_err(|e| format!("Failed to parse JSON config: {}", e))?;

    // a primeira fonte que abre decide o formato: partidas PGN ou avaliações JSONL
    let client = Client::new();
    let start = Instant::now();
    while !urls.is_empty() {
        let url = urls.remove(0);
        let Some(mut reader) = source::open(&client, &url) else {
            continue;
        };
        let result = match source::first_byte(&mut reader) {
            Some(b'[') => games::run(&text, &client, reader, &urls),
            Some(b'{') => eval::run(&text, &client, reader, &urls),
            _ => {
                println!("{} is neither PGN nor JSONL, skipping", url);
                continue;
            }
        };
        println!("Finished in {:.2?}", start.elapsed());
        return result;
    }
    Err("No source in zstd_database could be opened.".into())
}
