use crate::phase::Phase;
use serde::Deserialize;

/// Configuração para fontes `.pgn.zst`: partidas distribuídas em faixas de rating.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PgnConfig {
    /// Caminhos locais ou URLs HTTP(S), lidos em ordem como uma lista só.
    pub zstd_database: Vec<String>,
    /// Subpasta de saída em `output/`.
    pub name: Option<String>,
    pub groups: GroupsConfig,
    pub player: PlayerConfig,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct GroupsConfig {
    /// Valores aceitos do cabeçalho Event (igualdade exata). Vazio = qualquer um.
    pub events: Vec<String>,
    /// Valores aceitos do cabeçalho TimeControl (igualdade exata). Vazio = qualquer um.
    #[serde(default)]
    pub time_controls: Vec<String>,
    /// Número mínimo de plies (meio-lances) no movetext. 0 = sem mínimo.
    #[serde(default)]
    pub min_plies: u32,
    pub start: u32,
    pub end: u32,
    pub interval: u32,
    pub delta: i32,
    /// Partidas por faixa, ou posições por faixa e fase quando há `phases`. 0 = sem limite.
    pub size: u32,
    /// Vazio: as partidas inteiras vão para as faixas. Senão, tira posições das partidas, um grupo por
    /// faixa e fase, no máximo uma posição por fase de cada partida.
    #[serde(default)]
    pub phases: Vec<Phase>,
    /// Modo posições: meio-lances anteriores gravados com cada posição (a posição do início da janela e os
    /// lances até a amostra), para modelos que olham o histórico. 0 = sem janela.
    #[serde(default)]
    pub window: u32,
    /// Modo posições: pula as posições em que quem joga tem menos que isso no relógio (segundos), e as
    /// partidas sem `[%clk]`. 0 = sem filtro.
    #[serde(default)]
    pub min_clock: f64,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PlayerConfig {
    /// Máximo de partidas por jogador. 0 = sem limite.
    pub quota: u32,
    pub banned_string: Vec<String>,
    pub required_string: Vec<String>,
}

impl GroupsConfig {
    /// Largura da faixa; 0 no config significa 200.
    pub fn step(&self) -> u32 {
        if self.interval == 0 {
            200
        } else {
            self.interval
        }
    }
}

/// Configuração para fontes `.jsonl.zst` de posições avaliadas (o banco de avaliações do Lichess):
/// posições distribuídas em grupos de fase e avaliação.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct EvalConfig {
    pub zstd_database: Vec<String>,
    pub name: Option<String>,
    pub groups: EvalGroups,
    #[serde(default)]
    pub position: PositionConfig,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct EvalGroups {
    /// Fases aceitas; as outras são puladas.
    pub phases: Vec<Phase>,
    /// Limites das faixas de |cp|, em ordem crescente: [50, 150] dá 0-49, 50-149 e 150+. Mates vão para a última faixa.
    pub cp: Vec<i32>,
    /// Posições por fase e faixa. 0 = sem limite.
    pub size: u32,
}

#[derive(Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct PositionConfig {
    /// Avaliações mais rasas que isso são puladas (vale a avaliação mais funda de cada posição).
    #[serde(default)]
    pub min_depth: u32,
}

/// Pasta de saída de uma execução: `output/<name>`, ou `output` sem nome.
pub fn output_dir(name: &Option<String>) -> String {
    match name {
        Some(name) if !name.is_empty() => format!("output/{}", name),
        _ => "output".to_string(),
    }
}
