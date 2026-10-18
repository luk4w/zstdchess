//! Fontes JSONL de posições avaliadas (o banco de avaliações do Lichess, uma posição por linha):
//! posições distribuídas em grupos de fase e faixa de |cp|.

use crate::buckets::Buckets;
use crate::config::{EvalConfig, output_dir};
use crate::phase;
use crate::source::{self, Reader};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use shakmaty::Board;
use std::io::BufRead;

/// Mesma convenção do dataset do tfird: |cp| tem teto e mate conta como o teto.
const CP_CLAMP: i32 = 4000;

#[derive(Deserialize)]
struct Line {
    fen: String,
    evals: Vec<Eval>,
}

#[derive(Deserialize)]
struct Eval {
    pvs: Vec<Pv>,
    depth: u32,
}

#[derive(Deserialize)]
struct Pv {
    cp: Option<i32>,
    mate: Option<i32>,
    /// A variante em UCI, separada por espaços; o primeiro lance é o melhor.
    line: String,
}

/// Uma linha da saída. `cp` e `mate` são do ponto de vista das brancas, como na fonte.
#[derive(Serialize)]
struct Sample {
    fen: String,
    /// O melhor lance da avaliação, em UCI.
    #[serde(rename = "move")]
    mv: String,
    cp: i32,
    mate: Option<i32>,
    depth: u32,
}

const REJECT_LABELS: [&str; 4] = [
    "Invalid line",
    "Phase not taken",
    "No evaluation deep enough",
    "Bucket already full",
];

pub fn run(
    text: &str,
    client: &Client,
    first: Reader,
    rest: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let config: EvalConfig =
        serde_json::from_str(text).map_err(|e| format!("Failed to parse eval config: {}", e))?;
    let groups = &config.groups;
    if groups.phases.is_empty() || groups.cp.windows(2).any(|w| w[0] >= w[1]) {
        return Err("groups.phases must not be empty and groups.cp must be ascending.".into());
    }
    let base_out = output_dir(&config.name);
    let names = groups.phases.iter().flat_map(|p| {
        range_names(&groups.cp)
            .into_iter()
            .map(move |r| format!("{}_{}", p.name(), r))
    });
    let mut buckets = Buckets::new(&base_out, names.collect(), "jsonl.zst", groups.size)?;
    let ranges = groups.cp.len() + 1;

    let spinner = crate::spinner();
    let mut rejects = [0u64; REJECT_LABELS.len()];
    let mut read = 0u64;
    let mut line = String::with_capacity(4096);
    source::each(client, first, rest, |mut reader| {
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => return false,
                Ok(_) => {}
                Err(e) => {
                    println!("Error reading stream: {}", e);
                    return false;
                }
            }
            if line.trim().is_empty() {
                continue;
            }
            read += 1;
            if read % 100_000 == 0 {
                spinner.set_message(progress(read, &buckets));
            }
            match sample(&line, &config) {
                Err(reason) => rejects[reason] += 1,
                Ok((phase_index, sample)) => {
                    let range = groups
                        .cp
                        .iter()
                        .position(|&lim| sample.cp.abs() < lim)
                        .unwrap_or(groups.cp.len());
                    let bucket = phase_index * ranges + range;
                    if !buckets.has_room(bucket) {
                        rejects[3] += 1;
                        continue;
                    }
                    let mut out = serde_json::to_vec(&sample).expect("serialize sample");
                    out.push(b'\n');
                    buckets.write(bucket, &out);
                    if buckets.all_full() {
                        return true;
                    }
                }
            }
        }
    });

    spinner.finish_with_message(progress(read, &buckets));
    let mut s = String::new();
    s.push_str("=== Sampling summary ===\n");
    s.push_str(&format!("Sources: {}\n", config.zstd_database.join(", ")));
    let phases: Vec<_> = groups.phases.iter().map(|p| p.name()).collect();
    s.push_str(&format!("Phases: {:?}\n", phases));
    s.push_str(&format!(
        "|cp| range limits: {:?} (mate = {})\n",
        groups.cp, CP_CLAMP
    ));
    s.push_str(&format!("Min depth: {}\n", config.position.min_depth));
    s.push_str(&format!("Positions parsed: {}\n", read));
    let complete = if groups.size == 0 {
        "n/a (unlimited size)"
    } else if buckets.all_full() {
        "yes"
    } else {
        "NO"
    };
    s.push_str(&format!("All buckets full: {}\n\n", complete));
    s.push_str(
        "Discards (each position counted under the first filter it failed, in this order):\n",
    );
    for (label, count) in REJECT_LABELS.iter().zip(&rejects) {
        s.push_str(&format!("  {:<42} {:>12}\n", label, count));
    }
    s.push_str(&format!(
        "  {:<42} {:>12}\n\n",
        "Total discarded",
        rejects.iter().sum::<u64>()
    ));
    s.push_str("Positions per phase and |cp| range:\n");
    s.push_str(&buckets.table("Total positions"));
    buckets.finish()?;
    crate::write_summary(&base_out, &s)
}

/// Lê uma linha: o índice da fase dela no config e a amostra a gravar, ou o motivo do descarte.
fn sample(line: &str, config: &EvalConfig) -> Result<(usize, Sample), usize> {
    let parsed: Line = serde_json::from_str(line).map_err(|_| 0usize)?;
    let board: Board = parsed
        .fen
        .split(' ')
        .next()
        .and_then(|b| b.parse().ok())
        .ok_or(0usize)?;
    let phase = phase::of(&board);
    let phase_index = config
        .groups
        .phases
        .iter()
        .position(|&p| p == phase)
        .ok_or(1usize)?;
    let eval = parsed
        .evals
        .iter()
        .max_by_key(|e| e.depth)
        .filter(|e| e.depth >= config.position.min_depth)
        .ok_or(2usize)?;
    let pv = eval.pvs.first().ok_or(2usize)?;
    let cp = match (pv.cp, pv.mate) {
        (Some(cp), _) => cp.clamp(-CP_CLAMP, CP_CLAMP),
        (None, Some(m)) => {
            if m > 0 {
                CP_CLAMP
            } else {
                -CP_CLAMP
            }
        }
        (None, None) => return Err(2),
    };
    let mv = pv.line.split(' ').next().filter(|m| !m.is_empty()).ok_or(0usize)?;
    Ok((
        phase_index,
        Sample {
            fen: parsed.fen,
            mv: mv.to_string(),
            cp,
            mate: pv.mate,
            depth: eval.depth,
        },
    ))
}

/// "0_49", "50_149", ..., "1500_plus" para os limites [50, 150, ..., 1500].
fn range_names(limits: &[i32]) -> Vec<String> {
    let mut names = Vec::new();
    let mut low = 0;
    for &lim in limits {
        names.push(format!("{}_{}", low, lim - 1));
        low = lim;
    }
    names.push(format!("{}_plus", low));
    names
}

fn progress(read: u64, buckets: &Buckets) -> String {
    format!(
        "{} positions read | {} taken | {}/{} buckets full",
        read,
        buckets.total(),
        buckets.full(),
        buckets.counts.len()
    )
}
