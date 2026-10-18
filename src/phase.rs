//! Fase do jogo pelo critério do `Divider` do Lichess (scalachess):
//! - meio-jogo quando há no máximo 10 peças maiores e menores, ou uma última fileira tem menos de 4 peças do seu lado, ou as peças dos dois lados estão misturadas o bastante (mixedness > 150);
//! - final quando há no máximo 6 peças maiores e menores.

use serde::{Deserialize, Serialize};
use shakmaty::Board;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Opening,
    Middlegame,
    Endgame,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Opening => "opening",
            Phase::Middlegame => "middlegame",
            Phase::Endgame => "endgame",
        }
    }
}

fn majors_and_minors(board: &Board) -> usize {
    (board.occupied() & !(board.kings() | board.pawns())).count()
}

pub fn is_endgame(board: &Board) -> bool {
    majors_and_minors(board) <= 6
}

pub fn is_middlegame(board: &Board) -> bool {
    let white = board.white().0;
    let black = board.black().0;
    let backrank_sparse =
        (white & 0xFF).count_ones() < 4 || (black & (0xFF << 56)).count_ones() < 4;
    majors_and_minors(board) <= 10 || backrank_sparse || mixedness(white, black) > 150
}

/// A fase de uma posição sozinha (para posições avulsas, sem a partida em volta).
pub fn of(board: &Board) -> Phase {
    if is_endgame(board) {
        Phase::Endgame
    } else if is_middlegame(board) {
        Phase::Middlegame
    } else {
        Phase::Opening
    }
}

/// Fase ao longo de uma partida, como o Lichess divide: depois que o meio-jogo ou o final começa, não volta.
#[derive(Default)]
pub struct Divider {
    middlegame: bool,
    endgame: bool,
}

impl Divider {
    pub fn next(&mut self, board: &Board) -> Phase {
        self.endgame |= is_endgame(board);
        self.middlegame |= self.endgame || is_middlegame(board);
        if self.endgame {
            Phase::Endgame
        } else if self.middlegame {
            Phase::Middlegame
        } else {
            Phase::Opening
        }
    }
}

/// Soma, em cada região 2x2, do quanto os dois lados estão misturados nela, com peso pela altura no tabuleiro.
fn mixedness(white: u64, black: u64) -> i32 {
    let mut score = 0;
    for y in 0..7 {
        for x in 0..7 {
            let region = 0x0303u64 << (x + 8 * y);
            score += region_score(
                y + 1,
                (white & region).count_ones() as i32,
                (black & region).count_ones() as i32,
            );
        }
    }
    score
}

/// Pontuação de uma região 2x2 nas fileiras `y`..`y + 1` (y = 1..7) com `w` peças brancas e `b` pretas.
fn region_score(y: i32, w: i32, b: i32) -> i32 {
    match (w, b) {
        (0, 0) => 0,
        (1, 0) => 1 + (8 - y),
        (2, 0) => {
            if y > 2 {
                2 + (y - 2)
            } else {
                0
            }
        }
        (3, 0) | (4, 0) => {
            if y > 1 {
                3 + (y - 1)
            } else {
                0
            }
        }
        (0, 1) => 1 + y,
        (1, 1) => 5 + (3 - y).abs(),
        (2, 1) => 4 + y,
        (3, 1) => 5 + y,
        (0, 2) => {
            if y < 6 {
                2 + (6 - y)
            } else {
                0
            }
        }
        (1, 2) => 4 + (6 - y),
        (2, 2) => 7,
        (0, 3) | (0, 4) => {
            if y < 7 {
                3 + (7 - y)
            } else {
                0
            }
        }
        (1, 3) => 5 + (6 - y),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(fen: &str) -> Board {
        fen.split(' ').next().unwrap().parse().unwrap()
    }

    #[test]
    fn start_position_is_opening() {
        assert_eq!(
            of(&board(
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
            )),
            Phase::Opening
        );
    }

    #[test]
    fn developed_back_rank_is_middlegame() {
        // as brancas só têm Ta1, Tf1 e Rg1 na primeira fileira (menos de 4)
        let fen = "r4rk1/ppp1qppp/2np1n2/2b1p1B1/2B1P1b1/2NP1N2/PPP1QPPP/R4RK1 w - - 2 9";
        assert_eq!(of(&board(fen)), Phase::Middlegame);
    }

    #[test]
    fn few_pieces_is_endgame() {
        assert_eq!(
            of(&board("8/2p3p1/1b4k1/1P4Pp/8/6B1/6K1/8 w - - 4 51")),
            Phase::Endgame
        );
    }

    #[test]
    fn divider_does_not_go_back() {
        let mut d = Divider::default();
        assert_eq!(
            d.next(&board("8/2p3p1/1b4k1/1P4Pp/8/6B1/6K1/8")),
            Phase::Endgame
        );
        assert_eq!(
            d.next(&board("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR")),
            Phase::Endgame
        );
    }
}
