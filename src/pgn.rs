use std::io::BufRead;

/// Os cabeçalhos que os filtros olham; o resto da partida é mantido como está.
#[derive(Default)]
pub struct GameHeaders {
    pub event: String,
    pub time_control: String,
    pub white_title: String,
    pub black_title: String,
    pub white: String,
    pub black: String,
    pub white_elo: String,
    pub black_elo: String,
    pub result: String,
}

impl GameHeaders {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn set(&mut self, key: &str, value: &str) {
        let field = match key {
            "Event" => &mut self.event,
            "TimeControl" => &mut self.time_control,
            "WhiteTitle" => &mut self.white_title,
            "BlackTitle" => &mut self.black_title,
            "White" => &mut self.white,
            "Black" => &mut self.black,
            "WhiteElo" => &mut self.white_elo,
            "BlackElo" => &mut self.black_elo,
            "Result" => &mut self.result,
            _ => return,
        };
        field.replace_range(.., value);
    }
}

/// `[Chave "Valor"]` -> (Chave, Valor). Só é chamada em linhas que começam com '['.
fn parse_header(line: &str) -> Option<(&str, &str)> {
    let inner = line.strip_suffix(']')?.get(1..)?;
    let (key, value) = inner.split_once(' ')?;
    let value = value.strip_prefix('"')?.strip_suffix('"')?;
    Some((key, value))
}

/// Lê cada partida de um fluxo PGN e entrega a `on_game` (texto inteiro, cabeçalhos lidos).
/// `on_game` devolve true para parar a leitura.
/// Devolve true se a leitura foi parada por `on_game`, false no fim do fluxo.
pub fn read_games(
    mut reader: Box<dyn BufRead>,
    mut on_game: impl FnMut(&str, &GameHeaders) -> bool,
) -> bool {
    let mut game = String::with_capacity(16 * 1024);
    let mut headers = GameHeaders::default();
    let mut line_buffer = String::with_capacity(1024);
    let mut in_headers = true;

    loop {
        line_buffer.clear();
        let eof = match reader.read_line(&mut line_buffer) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => {
                println!("Error reading stream: {}", e);
                true
            }
        };
        let line = line_buffer.trim_end();

        // começa uma partida nova (ou o fluxo acabou): a partida no buffer está completa
        if eof || line.starts_with("[Event ") {
            if !game.is_empty() {
                if on_game(&game, &headers) {
                    return true;
                }
                game.clear();
                headers.clear();
                in_headers = true;
            }
            if eof {
                return false;
            }
        }

        if in_headers {
            if line.is_empty() {
                in_headers = false;
            } else if line.starts_with('[') {
                if let Some((k, v)) = parse_header(line) {
                    headers.set(k, v);
                }
            }
        }

        game.push_str(line);
        game.push('\n');
    }
}

/// O movetext: tudo depois da primeira linha em branco.
pub fn movetext(game: &str) -> &str {
    game.find("\n\n").map_or("", |idx| &game[idx + 2..])
}

/// Os lances SAN da linha principal de um movetext, ignorando números de lance ("1.", "1..."),
/// comentários ({ ... } e ; até o fim da linha), variantes ( ... ), NAGs e o marcador de fim de partida (1-0, 0-1, 1/2-1/2, *).
pub fn san_moves(movetext: &str) -> SanMoves<'_> {
    SanMoves {
        text: movetext,
        i: 0,
        var_depth: 0,
    }
}

pub struct SanMoves<'a> {
    text: &'a str,
    i: usize,
    var_depth: u32,
}

impl<'a> Iterator for SanMoves<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let bytes = self.text.as_bytes();
        while self.i < bytes.len() {
            match bytes[self.i] {
                b'{' => {
                    while self.i < bytes.len() && bytes[self.i] != b'}' {
                        self.i += 1;
                    }
                    self.i += 1;
                }
                b';' => {
                    while self.i < bytes.len() && bytes[self.i] != b'\n' {
                        self.i += 1;
                    }
                }
                b'(' => {
                    self.var_depth += 1;
                    self.i += 1;
                }
                b')' => {
                    self.var_depth = self.var_depth.saturating_sub(1);
                    self.i += 1;
                }
                c if c.is_ascii_whitespace() => self.i += 1,
                _ => {
                    let start = self.i;
                    while self.i < bytes.len()
                        && !bytes[self.i].is_ascii_whitespace()
                        && !matches!(bytes[self.i], b'{' | b'}' | b'(' | b')' | b';')
                    {
                        self.i += 1;
                    }
                    if self.var_depth > 0 {
                        continue;
                    }
                    let token = &self.text[start..self.i];
                    if token.starts_with('$') || matches!(token, "1-0" | "0-1" | "1/2-1/2" | "*") {
                        continue;
                    }
                    // tira o número de lance do início ("12." / "12..."), talvez colado no lance ("12.e4")
                    let rest = token.trim_start_matches(|c: char| c.is_ascii_digit());
                    let san = if rest.len() < token.len() && rest.starts_with('.') {
                        rest.trim_start_matches('.')
                    } else {
                        token
                    };
                    if !san.is_empty() {
                        return Some(san);
                    }
                }
            }
        }
        None
    }
}

/// Mesma convenção do modo de avaliações e do dataset do tfird: |cp| tem teto e mate conta como o teto.
const CP_CLAMP: i32 = 4000;

/// Um lance da linha principal com o que o Lichess anota no comentário logo depois dele.
#[derive(Debug, PartialEq)]
pub struct Annotated<'a> {
    pub san: &'a str,
    /// `[%clk h:mm:ss]`: relógio de quem fez o lance, depois dele, em segundos.
    pub clock: Option<f64>,
    /// `[%eval x]` / `[%eval #n]`: avaliação da posição depois do lance, em cp das brancas (mate = ±teto).
    pub eval: Option<i32>,
}

/// Os lances da linha principal com o relógio e a avaliação dos comentários que vêm logo depois de cada um.
/// Mesma tokenização de `san_moves`; os comentários dentro de variantes são ignorados.
pub fn annotated_moves(movetext: &str) -> Vec<Annotated<'_>> {
    let bytes = movetext.as_bytes();
    let mut out: Vec<Annotated> = Vec::new();
    let (mut i, mut depth) = (0usize, 0u32);
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                let start = i + 1;
                while i < bytes.len() && bytes[i] != b'}' {
                    i += 1;
                }
                let comment = &movetext[start.min(i)..i];
                i += 1;
                if depth == 0 {
                    if let Some(last) = out.last_mut() {
                        last.clock = last.clock.or_else(|| clock_tag(comment));
                        last.eval = last.eval.or_else(|| eval_tag(comment));
                    }
                }
            }
            b';' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'{' | b'}' | b'(' | b')' | b';')
                {
                    i += 1;
                }
                if depth > 0 {
                    continue;
                }
                let token = &movetext[start..i];
                if token.starts_with('$') || matches!(token, "1-0" | "0-1" | "1/2-1/2" | "*") {
                    continue;
                }
                let rest = token.trim_start_matches(|c: char| c.is_ascii_digit());
                let san = if rest.len() < token.len() && rest.starts_with('.') {
                    rest.trim_start_matches('.')
                } else {
                    token
                };
                // o Lichess cola ?, ??, ?!, ! no lance das partidas analisadas, e o San não os aceita
                let san = san.trim_end_matches(['?', '!']);
                if !san.is_empty() {
                    out.push(Annotated {
                        san,
                        clock: None,
                        eval: None,
                    });
                }
            }
        }
    }
    out
}

/// O valor de `[%tag valor]` dentro de um comentário.
fn tag<'a>(comment: &'a str, name: &str) -> Option<&'a str> {
    let start = comment.find(name)? + name.len();
    let rest = comment[start..].trim_start();
    Some(&rest[..rest.find(']')?])
}

/// `h:mm:ss` ou `h:mm:ss.d` -> segundos.
fn clock_tag(comment: &str) -> Option<f64> {
    let value = tag(comment, "[%clk")?.trim();
    let mut total = 0.0;
    for part in value.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total)
}

/// `0.17` (peões) ou `#-3` (mate) -> cp das brancas, com teto.
fn eval_tag(comment: &str) -> Option<i32> {
    let value = tag(comment, "[%eval")?.trim();
    if let Some(mate) = value.strip_prefix('#') {
        mate.parse::<i32>().ok()?;
        return Some(if mate.starts_with('-') { -CP_CLAMP } else { CP_CLAMP });
    }
    let pawns: f64 = value.parse().ok()?;
    Some(((pawns * 100.0).round() as i32).clamp(-CP_CLAMP, CP_CLAMP))
}

/// Número de plies de um movetext, contando no máximo `limit`.
pub fn count_plies(movetext: &str, limit: u32) -> u32 {
    san_moves(movetext).take(limit as usize).count() as u32
}

#[cfg(test)]
mod tests {
    use super::{Annotated, annotated_moves, count_plies, parse_header, san_moves};

    #[test]
    fn annotated_moves_drop_lichess_glyphs() {
        // partidas analisadas trazem ?, ??, ?!, ! colados no lance; o San não os aceita
        let mt = "1. e4 { [%eval 0.2] } 1... f6?! { [%eval 0.9] } 2. d4 { [%eval 0.9] } 2... g5?? { [%eval #1] } 3. Qh5#! 1-0";
        let moves = annotated_moves(mt);
        let san: Vec<_> = moves.iter().map(|m| m.san).collect();
        assert_eq!(san, ["e4", "f6", "d4", "g5", "Qh5#"]);
        for san in san {
            assert!(san.parse::<shakmaty::san::San>().is_ok(), "{san}");
        }
        assert!("f6?!".parse::<shakmaty::san::San>().is_err());
    }

    #[test]
    fn reads_clock_and_eval_of_each_move() {
        let mt = "1. e4 { [%eval 0.17] [%clk 0:03:00] } 1... c5 { [%eval 0.3] [%clk 0:02:58] } \
                  2. Nf3 { [%clk 0:02:57.5] } 2... d6 { [%eval #-3] [%clk 0:02:50] } \
                  3. d4 (3. Bb5+ { [%clk 0:00:01] } Bd7) 3... cxd4 { [%eval -0.5] } 0-1";
        let moves = annotated_moves(mt);
        let san: Vec<_> = moves.iter().map(|m| m.san).collect();
        assert_eq!(san, ["e4", "c5", "Nf3", "d6", "d4", "cxd4"]);
        assert_eq!(
            moves[0],
            Annotated {
                san: "e4",
                clock: Some(180.0),
                eval: Some(17)
            }
        );
        assert_eq!(moves[1].eval, Some(30));
        assert_eq!(moves[2].clock, Some(177.5));
        assert_eq!(moves[2].eval, None);
        assert_eq!(moves[3].eval, Some(-4000));
        // o comentário da variante não vai para 3. d4
        assert_eq!(moves[4].clock, None);
        assert_eq!(moves[5].eval, Some(-50));
    }

    #[test]
    fn counts_lichess_movetext_with_clocks() {
        let mt =
            "1. e4 { [%clk 0:10:00] } 1... e5 { [%clk 0:10:00] } 2. Nf3 { [%clk 0:09:58] } 1-0";
        assert_eq!(count_plies(mt, u32::MAX), 3);
    }

    #[test]
    fn ignores_variations_nags_and_results() {
        let mt = "1.e4 $1 e5 (1... c5 2. Nf3) 2. Nf3 $2 Nc6 ; comment 3. Bb5\n3. Bb5 a6 1/2-1/2";
        assert_eq!(count_plies(mt, u32::MAX), 6);
        let moves: Vec<_> = san_moves(mt).collect();
        assert_eq!(moves, ["e4", "e5", "Nf3", "Nc6", "Bb5", "a6"]);
    }

    #[test]
    fn empty_and_result_only() {
        assert_eq!(count_plies("", u32::MAX), 0);
        assert_eq!(count_plies("0-1", u32::MAX), 0);
        assert_eq!(count_plies("*", u32::MAX), 0);
    }

    #[test]
    fn stops_at_limit() {
        assert_eq!(count_plies("1. e4 e5 2. Nf3 Nc6", 2), 2);
    }

    #[test]
    fn parses_headers() {
        assert_eq!(
            parse_header(r#"[WhiteElo "1850"]"#),
            Some(("WhiteElo", "1850"))
        );
        assert_eq!(
            parse_header(r#"[Event "Rated Rapid game"]"#),
            Some(("Event", "Rated Rapid game"))
        );
        assert_eq!(parse_header("[Broken"), None);
    }
}
