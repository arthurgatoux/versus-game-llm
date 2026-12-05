use std::collections::HashMap;

use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::zobrist::Zobrist64;
use shakmaty::{CastlingMode, Color, EnPassantMode, File, Move, Position, Rank, Role, Square};

use crate::{Board, Cell, Game, GameError, GameKind, Outcome, Piece, Side};

pub struct Chess {
    pos: shakmaty::Chess,
    history: Vec<String>,
    seen: HashMap<u64, u8>,
}

impl Default for Chess {
    fn default() -> Self {
        Self::new(shakmaty::Chess::default())
    }
}

impl Chess {
    fn new(pos: shakmaty::Chess) -> Self {
        let mut game = Self {
            pos,
            history: Vec::new(),
            seen: HashMap::new(),
        };
        game.remember();
        game
    }

    pub fn from_fen(fen: &str) -> Result<Self, GameError> {
        let bad = || GameError::BadPosition(fen.to_owned());
        let pos = fen
            .parse::<Fen>()
            .map_err(|_| bad())?
            .into_position(CastlingMode::Standard)
            .map_err(|_| bad())?;
        Ok(Self::new(pos))
    }

    fn key(&self) -> u64 {
        self.pos.zobrist_hash::<Zobrist64>(EnPassantMode::Legal).0
    }

    fn remember(&mut self) {
        *self.seen.entry(self.key()).or_default() += 1;
    }

    fn moves(&self) -> impl Iterator<Item = (String, Move)> {
        self.pos
            .legal_moves()
            .into_iter()
            .map(|m| (UciMove::from_standard(m).to_string(), m))
    }
}

impl Game for Chess {
    fn kind(&self) -> GameKind {
        GameKind::Chess
    }

    fn turn(&self) -> Side {
        match self.pos.turn() {
            Color::White => Side::White,
            Color::Black => Side::Black,
        }
    }

    fn legal_moves(&self) -> Vec<String> {
        if self.outcome().is_some() {
            return Vec::new();
        }
        self.moves().map(|(s, _)| s).collect()
    }

    fn play(&mut self, mv: &str) -> Result<(), GameError> {
        let illegal = || GameError::IllegalMove(mv.to_owned());
        if self.outcome().is_some() {
            return Err(illegal());
        }
        let (_, m) = self.moves().find(|(s, _)| s == mv).ok_or_else(illegal)?;
        self.pos.play_unchecked(m);
        self.history.push(mv.to_owned());
        self.remember();
        Ok(())
    }

    fn resolve(&self, input: &str) -> Option<String> {
        let text = input.trim();
        let compact: String = text
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let legal = self.legal_moves();
        if legal.contains(&compact) {
            return Some(compact);
        }
        // Notation algébrique (« Nf3 », « d5 », « O-O »), sensible à la casse.
        let castled = text.replace('0', "O");
        let san: SanPlus = castled.parse().ok()?;
        let m = san.san.to_move(&self.pos).ok()?;
        let uci = UciMove::from_standard(m).to_string();
        legal.contains(&uci).then_some(uci)
    }

    fn outcome(&self) -> Option<Outcome> {
        if self.pos.is_checkmate() {
            Some(Outcome::Win(self.turn().other(), "échec et mat"))
        } else if self.pos.is_stalemate() {
            Some(Outcome::Draw("pat"))
        } else if self.pos.is_insufficient_material() {
            Some(Outcome::Draw("matériel insuffisant"))
        } else if self.seen.get(&self.key()).is_some_and(|&n| n >= 3) {
            Some(Outcome::Draw("triple répétition"))
        } else if self.pos.halfmoves() >= 100 {
            Some(Outcome::Draw("règle des 50 coups"))
        } else {
            None
        }
    }

    fn position(&self) -> String {
        Fen::from_position(&self.pos, EnPassantMode::Legal).to_string()
    }

    fn board(&self) -> Board {
        let mut cells = Vec::with_capacity(64);
        for rank in (0..8).rev() {
            for file in 0..8 {
                let square = Square::from_coords(File::new(file), Rank::new(rank));
                let piece = self.pos.board().piece_at(square).map(|p| {
                    let side = match p.color {
                        Color::White => Side::White,
                        Color::Black => Side::Black,
                    };
                    // Glyphes pleins pour les deux camps : la couleur vient du CSS.
                    let (glyph, name) = match p.role {
                        Role::Pawn => ('♟', "pion"),
                        Role::Knight => ('♞', "cavalier"),
                        Role::Bishop => ('♝', "fou"),
                        Role::Rook => ('♜', "tour"),
                        Role::Queen => ('♛', "dame"),
                        Role::King => ('♚', "roi"),
                    };
                    Piece { side, glyph, name }
                });
                cells.push(Cell {
                    name: square.to_string(),
                    dark: (rank + file) % 2 == 0,
                    piece,
                });
            }
        }
        Board { size: 8, cells }
    }

    fn history(&self) -> &[String] {
        &self.history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(game: &Chess, mv: &str) -> bool {
        game.legal_moves().iter().any(|m| m == mv)
    }

    #[test]
    fn checkmate() {
        let mut g = Chess::default();
        for mv in ["f2f3", "e7e5", "g2g4", "d8h4"] {
            g.play(mv).unwrap();
        }
        assert_eq!(g.outcome(), Some(Outcome::Win(Side::Black, "échec et mat")));
        assert!(g.legal_moves().is_empty());
        assert!(g.play("a2a3").is_err());
    }

    #[test]
    fn stalemate() {
        let g = Chess::from_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        assert_eq!(g.outcome(), Some(Outcome::Draw("pat")));
    }

    #[test]
    fn castling_both_sides() {
        let mut g = Chess::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        assert!(has(&g, "e1g1") && has(&g, "e1c1"));
        g.play("e1g1").unwrap();
        assert!(g.position().starts_with("r3k2r/8/8/8/8/8/8/R4RK1"));
        assert!(has(&g, "e8c8"));
    }

    #[test]
    fn en_passant_only_immediately() {
        let mut g = Chess::default();
        for mv in ["e2e4", "a7a6", "e4e5", "d7d5"] {
            g.play(mv).unwrap();
        }
        assert!(has(&g, "e5d6"));
        g.play("h2h3").unwrap();
        g.play("h7h6").unwrap();
        assert!(!has(&g, "e5d6"));
    }

    #[test]
    fn promotion() {
        let mut g = Chess::from_fen("8/P6k/8/8/8/8/7K/8 w - - 0 1").unwrap();
        for mv in ["a7a8q", "a7a8r", "a7a8b", "a7a8n"] {
            assert!(has(&g, mv));
        }
        assert!(!has(&g, "a7a8"));
        g.play("a7a8n").unwrap();
        assert!(g.position().starts_with("N7"));
    }

    #[test]
    fn threefold_repetition() {
        let mut g = Chess::default();
        for mv in ["g1f3", "g8f6", "f3g1", "f6g8"].repeat(2) {
            g.play(mv).unwrap();
        }
        assert_eq!(g.outcome(), Some(Outcome::Draw("triple répétition")));
    }

    #[test]
    fn fifty_moves_and_insufficient_material() {
        let mut g = Chess::from_fen("7k/8/8/8/8/8/R7/K7 w - - 99 80").unwrap();
        g.play("a2b2").unwrap();
        assert_eq!(g.outcome(), Some(Outcome::Draw("règle des 50 coups")));
        let g = Chess::from_fen("7k/8/8/8/8/8/8/KB6 w - - 0 1").unwrap();
        assert_eq!(g.outcome(), Some(Outcome::Draw("matériel insuffisant")));
    }
}
