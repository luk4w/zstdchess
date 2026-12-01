//! Fontes PGN: partidas filtradas pelos cabeçalhos e distribuídas em faixas de rating, inteiras ou como posições tiradas delas (um grupo por faixa e fase).

use crate::buckets::Buckets;
use crate::config::{PgnConfig, output_dir};
use crate::pgn::{self, GameHeaders};
use crate::phase::Divider;
use crate::source::{self, Reader};
use indicatif::ProgressBar;
use reqwest::blocking::Client;
use serde::Serialize;
use shakmaty::fen::Fen;
use shakmaty::san::San;
use shakmaty::zobrist::Zobrist64;
use shakmaty::{CastlingMode, Chess, EnPassantMode, Move, Position};
use std::collections::{HashMap, HashSet, VecDeque};

/// Os primeiros plies de uma partida são pulados ao tirar posições: se repetem na maioria das partidas.
const SKIP_PLIES: usize = 8;

/// Motivos de descarte, na ordem em que os filtros são avaliados.
/// Cada partida descartada conta só no primeiro filtro em que falha.
#[derive(Clone, Copy)]
enum Reject {
    Event,
    TimeControl,
    BannedTitle,
    RequiredTitle,
    InvalidHeaders,
    Delta,
    OutOfRange,
    BracketFull,
    PlayerQuota,
    MinPlies,
}

const REJECT_LABELS: [&str; 10] = [
    "Event not accepted",
    "TimeControl not accepted",
    "Banned title (e.g. BOT)",
    "Required title missing",
    "Missing/invalid player or rating headers",
    "Rating difference > delta",
    "Bracket below start",
    "Bracket already full",
    "Player quota exhausted",
    "Too few plies",
];

/// Uma linha da saída de posições.
#[derive(Serialize)]
struct Sample<'a> {
    fen: String,
    /// O lance jogado a partir desta posição, em UCI.
    #[serde(rename = "move")]
    mv: String,
    ply: usize,
    result: &'a str,
    white_elo: i32,
    black_elo: i32,
    /// Zobrist da posição (peças, quem joga, roques, en passant), em hexadecimal: o mesmo valor usado para
    /// não repetir posições.
    hash: String,
    /// Com `window`: a posição `window_moves.len()` meio-lances antes desta...
    #[serde(skip_serializing_if = "Option::is_none")]
    window_fen: Option<String>,
    /// ...e os lances (UCI) que levam dela até esta.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    window_moves: Vec<String>,
    /// Relógio de quem joga antes do lance e depois dele, em segundos (`[%clk]`; antes do primeiro lance de
    /// cada lado vale a base do TimeControl).
    #[serde(skip_serializing_if = "Option::is_none")]
    clock: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clock_after: Option<f64>,
    /// `[%eval]` desta posição (anotado depois do lance anterior), em cp das brancas, mate = ±4000.
    #[serde(skip_serializing_if = "Option::is_none")]
    eval: Option<i32>,
}

struct Pick {
    fen: String,
    mv: String,
    ply: usize,
    hash: u64,
    window_fen: Option<String>,
    window_moves: Vec<String>,
    clock: Option<f64>,
    clock_after: Option<f64>,
    eval: Option<i32>,
}

struct Sampler<'a> {
    config: &'a PgnConfig,
    /// Rating inferior de cada faixa.
    brackets: Vec<u32>,
    /// Modo partidas: um grupo por faixa. Modo posições: faixa por faixa, um grupo por faixa e fase.
    buckets: Buckets,
    player_counts: HashMap<String, u32>,
    rejects: [u64; REJECT_LABELS.len()],
    games: u64,
    /// Modo posições: partidas que passaram nos filtros mas não deram nenhuma posição nova.
    no_position: u64,
    seen: HashSet<u64>,
    rng: u64,
}

pub fn run(
    text: &str,
    client: &Client,
    first: Reader,
    rest: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let config: PgnConfig =
        serde_json::from_str(text).map_err(|e| format!("Failed to parse PGN config: {}", e))?;
    let base_out = output_dir(&config.name);
    let mut sampler = Sampler::new(&config, &base_out)?;

    let spinner = crate::spinner();
    source::each(client, first, rest, |reader| {
        pgn::read_games(reader, |game, hdrs| {
            sampler.process_game(game, hdrs);
            if sampler.games % 5_000 == 0 {
                spinner.set_message(sampler.progress());
            }
            sampler.buckets.all_full()
        })
    });
    finish(sampler, &spinner, &base_out)
}

fn finish(
    sampler: Sampler,
    spinner: &ProgressBar,
    base_out: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    spinner.finish_with_message(sampler.progress());
    let summary = sampler.summary();
    sampler.buckets.finish()?;
    crate::write_summary(base_out, &summary)
}

impl<'a> Sampler<'a> {
    fn new(config: &'a PgnConfig, base_out: &str) -> std::io::Result<Self> {
        let groups = &config.groups;
        let mut brackets = Vec::new();
        let mut low = groups.start;
        while low <= groups.end {
            brackets.push(low);
            low += groups.step();
        }
        let bracket_names = brackets
            .iter()
            .map(|&low| bracket_name(low, groups.step(), groups.start, groups.end));
        let buckets = if groups.phases.is_empty() {
            Buckets::new(base_out, bracket_names.collect(), "pgn", groups.size)?
        } else {
            let names = bracket_names
                .flat_map(|b| {
                    groups
                        .phases
                        .iter()
                        .map(move |p| format!("{}_{}", b, p.name()))
                })
                .collect();
            Buckets::new(base_out, names, "jsonl.zst", groups.size)?
        };
        Ok(Self {
            config,
            brackets,
            buckets,
            player_counts: HashMap::new(),
            rejects: [0; REJECT_LABELS.len()],
            games: 0,
            no_position: 0,
            seen: HashSet::new(),
            rng: 0x9E37_79B9_7F4A_7C15,
        })
    }

    fn positions_mode(&self) -> bool {
        !self.config.groups.phases.is_empty()
    }

    /// Baldes de uma faixa: ela mesma no modo partidas, um por fase no modo posições.
    fn bracket_buckets(&self, bracket: usize) -> std::ops::Range<usize> {
        let n = self.config.groups.phases.len().max(1);
        bracket * n..(bracket + 1) * n
    }

    fn process_game(&mut self, game: &str, hdrs: &GameHeaders) {
        self.games += 1;
        let bracket = match self.evaluate(game, hdrs) {
            Ok(b) => b,
            Err(reason) => {
                self.rejects[reason as usize] += 1;
                return;
            }
        };
        if self.positions_mode() {
            if self.take_positions(game, hdrs, bracket) == 0 {
                self.no_position += 1;
                return;
            }
        } else {
            self.buckets.write(bracket, game.as_bytes());
        }
        if self.config.player.quota > 0 {
            *self.player_counts.entry(hdrs.white.clone()).or_insert(0) += 1;
            *self.player_counts.entry(hdrs.black.clone()).or_insert(0) += 1;
        }
    }

    /// Roda todos os filtros sem efeitos colaterais e devolve o índice da faixa.
    /// Os testes baratos de cabeçalho vêm primeiro; o movetext só é lido nas partidas que passaram em todos.
    fn evaluate(&self, game: &str, hdrs: &GameHeaders) -> Result<usize, Reject> {
        let groups = &self.config.groups;
        let player = &self.config.player;

        if !groups.events.is_empty() && !groups.events.contains(&hdrs.event) {
            return Err(Reject::Event);
        }
        if !groups.time_controls.is_empty() && !groups.time_controls.contains(&hdrs.time_control) {
            return Err(Reject::TimeControl);
        }
        if player
            .banned_string
            .iter()
            .any(|b| hdrs.white_title == *b || hdrs.black_title == *b)
        {
            return Err(Reject::BannedTitle);
        }
        if !player.required_string.is_empty()
            && !player
                .required_string
                .iter()
                .any(|r| hdrs.white_title == *r || hdrs.black_title == *r)
        {
            return Err(Reject::RequiredTitle);
        }

        if hdrs.white.is_empty() || hdrs.black.is_empty() {
            return Err(Reject::InvalidHeaders);
        }
        let (w_rating, b_rating) = ratings(hdrs).ok_or(Reject::InvalidHeaders)?;
        if (w_rating - b_rating).abs() > groups.delta {
            return Err(Reject::Delta);
        }

        // a partida vai para a faixa do jogador de rating maior, ou para a
        // do de rating menor quando a primeira está fora do intervalo ou cheia
        let step = groups.step() as i32;
        let end = groups.end as i32;
        let bracket_of = |r: i32| ((r / step) * step).min(end);
        let (w, b) = (bracket_of(w_rating), bracket_of(b_rating));
        let in_range: Vec<usize> = [w.max(b), w.min(b)]
            .into_iter()
            .filter(|&low| low >= groups.start as i32)
            .filter_map(|low| self.brackets.iter().position(|&br| br == low as u32))
            .collect();
        if in_range.is_empty() {
            return Err(Reject::OutOfRange);
        }
        let Some(bracket) = in_range
            .into_iter()
            .find(|&i| self.bracket_buckets(i).any(|k| self.buckets.has_room(k)))
        else {
            return Err(Reject::BracketFull);
        };

        if player.quota > 0 {
            let count = |name: &String| *self.player_counts.get(name).unwrap_or(&0);
            if count(&hdrs.white) >= player.quota || count(&hdrs.black) >= player.quota {
                return Err(Reject::PlayerQuota);
            }
        }

        if groups.min_plies > 0
            && pgn::count_plies(pgn::movetext(game), groups.min_plies) < groups.min_plies
        {
            return Err(Reject::MinPlies);
        }

        Ok(bracket)
    }

    /// Reproduz a partida e grava no máximo uma posição por fase nos grupos da faixa que têm espaço,
    /// sorteada entre as posições daquela fase ainda não tiradas. Devolve quantas foram gravadas.
    fn take_positions(&mut self, game: &str, hdrs: &GameHeaders, bracket: usize) -> usize {
        let groups = &self.config.groups;
        let phases = &groups.phases;
        let window = groups.window as usize;
        let min_clock = groups.min_clock;
        let first = self.bracket_buckets(bracket).start;
        let mut picks: Vec<Option<Pick>> = phases.iter().map(|_| None).collect();
        let mut candidates = vec![0u64; phases.len()];

        // relógio de cada lado antes do lance (0 = brancas); antes do primeiro lance, a base do TimeControl
        let base = time_control_base(&hdrs.time_control);
        let mut clocks = [base, base];
        // [%eval] da posição atual (o anotado depois do lance anterior)
        let mut eval = None;
        // as últimas `window` posições e os lances jogados nelas
        let mut history: VecDeque<(Chess, Move)> = VecDeque::with_capacity(window + 1);

        let mut pos = Chess::default();
        let mut divider = Divider::default();
        for (ply, ann) in pgn::annotated_moves(pgn::movetext(game)).into_iter().enumerate() {
            let Some(mv) = ann.san.parse::<San>().ok().and_then(|s| s.to_move(&pos).ok()) else {
                break;
            };
            let side = ply % 2;
            let clock = clocks[side];
            let phase = divider.next(pos.board());
            let clock_ok = min_clock <= 0.0 || clock.is_some_and(|c| c >= min_clock);
            if ply >= SKIP_PLIES && clock_ok {
                if let Some(k) = phases.iter().position(|&p| p == phase) {
                    let hash = pos.zobrist_hash::<Zobrist64>(EnPassantMode::Legal).0;
                    if self.buckets.has_room(first + k) && !self.seen.contains(&hash) {
                        // reservoir sampling: a n-ésima candidata substitui a escolhida com probabilidade 1/n
                        candidates[k] += 1;
                        if self.random_below(candidates[k]) == 0 {
                            let fen = Fen::from_position(&pos, EnPassantMode::Legal).to_string();
                            let uci = mv.to_uci(CastlingMode::Standard).to_string();
                            let window_fen = history
                                .front()
                                .filter(|_| window > 0)
                                .map(|(p, _)| Fen::from_position(p, EnPassantMode::Legal).to_string());
                            let window_moves = history
                                .iter()
                                .map(|(_, m)| m.to_uci(CastlingMode::Standard).to_string())
                                .collect();
                            picks[k] = Some(Pick {
                                fen,
                                mv: uci,
                                ply,
                                hash,
                                window_fen,
                                window_moves,
                                clock,
                                clock_after: ann.clock,
                                eval,
                            });
                        }
                    }
                }
            }
            if window > 0 {
                history.push_back((pos.clone(), mv.clone()));
                if history.len() > window {
                    history.pop_front();
                }
            }
            if ann.clock.is_some() {
                clocks[side] = ann.clock;
            }
            eval = ann.eval;
            pos.play_unchecked(mv);
        }

        let (white_elo, black_elo) = ratings(hdrs).unwrap_or_default();
        let mut written = 0;
        for (k, pick) in picks.into_iter().enumerate() {
            let Some(pick) = pick else { continue };
            let sample = Sample {
                fen: pick.fen,
                mv: pick.mv,
                ply: pick.ply,
                result: &hdrs.result,
                white_elo,
                black_elo,
                hash: format!("{:016x}", pick.hash),
                window_fen: pick.window_fen,
                window_moves: pick.window_moves,
                clock: pick.clock,
                clock_after: pick.clock_after,
                eval: pick.eval,
            };
            let mut line = serde_json::to_vec(&sample).expect("serialize sample");
            line.push(b'\n');
            self.buckets.write(first + k, &line);
            self.seen.insert(pick.hash);
            written += 1;
        }
        written
    }

    /// xorshift64: execuções reproduzíveis sem uma dependência a mais.
    fn random_below(&mut self, n: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng % n
    }

    fn progress(&self) -> String {
        let unit = if self.positions_mode() {
            "positions"
        } else {
            "accepted"
        };
        format!(
            "{} games read | {} {} | {}/{} buckets full",
            self.games,
            self.buckets.total(),
            unit,
            self.buckets.full(),
            self.buckets.counts.len()
        )
    }

    fn summary(&self) -> String {
        let groups = &self.config.groups;
        let mut s = String::new();
        s.push_str("=== Sampling summary ===\n");
        s.push_str(&format!(
            "Sources: {}\n",
            self.config.zstd_database.join(", ")
        ));
        s.push_str(&format!("Events accepted: {:?}\n", groups.events));
        s.push_str(&format!(
            "TimeControls accepted: {:?}\n",
            groups.time_controls
        ));
        s.push_str(&format!("Min plies: {}\n", groups.min_plies));
        s.push_str(&format!("Max rating delta: {}\n", groups.delta));
        s.push_str(&format!("Player quota: {}\n", self.config.player.quota));
        if self.positions_mode() {
            let names: Vec<_> = groups.phases.iter().map(|p| p.name()).collect();
            s.push_str(&format!(
                "Phases: {:?} (first {} plies skipped)\n",
                names, SKIP_PLIES
            ));
            s.push_str(&format!("History window: {} plies\n", groups.window));
            s.push_str(&format!("Min clock of the side to move: {} s\n", groups.min_clock));
        }
        s.push_str(&format!("Games parsed: {}\n", self.games));
        let complete = if groups.size == 0 {
            "n/a (unlimited size)"
        } else if self.buckets.all_full() {
            "yes"
        } else {
            "NO"
        };
        s.push_str(&format!("All brackets full: {}\n\n", complete));

        s.push_str(
            "Discards (each game counted under the first filter it failed, in this order):\n",
        );
        for (label, count) in REJECT_LABELS.iter().zip(&self.rejects) {
            s.push_str(&format!("  {:<42} {:>12}\n", label, count));
        }
        if self.positions_mode() {
            s.push_str(&format!(
                "  {:<42} {:>12}\n",
                "No new position for a bucket with room", self.no_position
            ));
        }
        let discarded = self.rejects.iter().sum::<u64>() + self.no_position;
        s.push_str(&format!(
            "  {:<42} {:>12}\n\n",
            "Total discarded", discarded
        ));

        if self.positions_mode() {
            s.push_str("Positions per bracket and phase:\n");
            s.push_str(&self.buckets.table("Total positions"));
        } else {
            s.push_str("Accepted per bracket:\n");
            s.push_str(&self.buckets.table("Total accepted"));
        }
        s
    }
}

/// Base do TimeControl em segundos ("180+0" -> 180); None para "-" (correspondência) ou formato desconhecido.
fn time_control_base(tc: &str) -> Option<f64> {
    tc.split('+').next()?.parse().ok()
}

fn ratings(hdrs: &GameHeaders) -> Option<(i32, i32)> {
    Some((hdrs.white_elo.parse().ok()?, hdrs.black_elo.parse().ok()?))
}

/// A faixa `start` guarda também adversários com rating abaixo de `start` ("minus"),
/// assim como a faixa `end` guarda todo rating a partir de `end` ("plus").
fn bracket_name(low: u32, step: u32, start: u32, end: u32) -> String {
    if low >= end {
        format!("bracket_{}_plus", low)
    } else if low == start {
        format!("bracket_{}_minus", low)
    } else {
        format!("bracket_{}_{}", low, low + step - 1)
    }
}
