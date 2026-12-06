use crate::{Board, Cell, Game, GameError, GameKind, Outcome, Piece, Side};

pub const COLS: usize = 7;
pub const ROWS: usize = 6;

/// Puissance 4 : un coup est la lettre de la colonne (`a` à `g`), le jeton tombe tout en bas.
#[derive(Default)]
pub struct Connect4 {
    /// `grid[0]` est la rangée du bas.
    grid: [[Option<Side>; COLS]; ROWS],
    history: Vec<String>,
    won: bool,
}

fn column_name(c: usize) -> char {
    (b'a' + c as u8) as char
}

impl Connect4 {
    fn free_row(&self, c: usize) -> Option<usize> {
        (0..ROWS).find(|&r| self.grid[r][c].is_none())
    }

    fn aligned(&self, r: usize, c: usize) -> bool {
        let side = self.grid[r][c];
        [(0, 1), (1, 0), (1, 1), (1, -1)]
            .into_iter()
            .any(|(dr, dc)| {
                let run = |sign: isize| {
                    (1..4)
                        .take_while(|&k| {
                            let (rr, cc) = (r as isize + sign * k * dr, c as isize + sign * k * dc);
                            (0..ROWS as isize).contains(&rr)
                                && (0..COLS as isize).contains(&cc)
                                && self.grid[rr as usize][cc as usize] == side
                        })
                        .count()
                };
                1 + run(1) + run(-1) >= 4
            })
    }
}

impl Game for Connect4 {
    fn kind(&self) -> GameKind {
        GameKind::Connect4
    }

    fn turn(&self) -> Side {
        if self.history.len().is_multiple_of(2) {
            Side::White
        } else {
            Side::Black
        }
    }

    fn legal_moves(&self) -> Vec<String> {
        if self.outcome().is_some() {
            return Vec::new();
        }
        (0..COLS)
            .filter(|&c| self.free_row(c).is_some())
            .map(|c| column_name(c).to_string())
            .collect()
    }

    fn play(&mut self, mv: &str) -> Result<(), GameError> {
        let illegal = || GameError::IllegalMove(mv.to_owned());
        if self.outcome().is_some() {
            return Err(illegal());
        }
        let c = (0..COLS)
            .find(|&c| column_name(c).to_string() == mv)
            .ok_or_else(illegal)?;
        let r = self.free_row(c).ok_or_else(illegal)?;
        self.grid[r][c] = Some(self.turn());
        self.won = self.aligned(r, c);
        self.history.push(mv.to_owned());
        Ok(())
    }

    fn resolve(&self, input: &str) -> Option<String> {
        let compact: String = input
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        // Les colonnes peuvent aussi être données par leur numéro, de 1 à 7.
        let name = match compact.parse::<usize>() {
            Ok(n @ 1..=COLS) => column_name(n - 1).to_string(),
            _ => compact,
        };
        self.legal_moves().into_iter().find(|m| *m == name)
    }

    fn outcome(&self) -> Option<Outcome> {
        if self.won {
            Some(Outcome::Win(self.turn().other(), "quatre jetons alignés"))
        } else if self.history.len() == ROWS * COLS {
            Some(Outcome::Draw("grille pleine"))
        } else {
            None
        }
    }

    /// Rangées de haut en bas séparées par « / » (`W` blancs, `B` noirs, `.` vide), puis le trait.
    fn position(&self) -> String {
        let rows: Vec<String> = self
            .grid
            .iter()
            .rev()
            .map(|row| {
                row.iter()
                    .map(|s| match s {
                        Some(Side::White) => 'W',
                        Some(Side::Black) => 'B',
                        None => '.',
                    })
                    .collect()
            })
            .collect();
        format!("{} {}", rows.join("/"), self.turn().as_str())
    }

    fn board(&self) -> Board {
        let mut cells = Vec::with_capacity(ROWS * COLS);
        for r in (0..ROWS).rev() {
            for (c, slot) in self.grid[r].iter().enumerate() {
                cells.push(Cell {
                    name: format!("{}{}", column_name(c), r + 1),
                    dark: false,
                    piece: slot.map(|side| Piece {
                        side,
                        glyph: '●',
                        name: "jeton",
                    }),
                });
            }
        }
        // `size` est la largeur : le plateau compte moins de rangées que de colonnes.
        Board { size: COLS, cells }
    }

    fn history(&self) -> &[String] {
        &self.history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(moves: &[&str]) -> Connect4 {
        let mut g = Connect4::default();
        for mv in moves {
            g.play(mv).unwrap();
        }
        g
    }

    #[test]
    fn vertical_win() {
        let g = play(&["a", "b", "a", "b", "a", "b", "a"]);
        assert_eq!(
            g.outcome(),
            Some(Outcome::Win(Side::White, "quatre jetons alignés"))
        );
        assert!(g.legal_moves().is_empty());
    }

    #[test]
    fn horizontal_win_for_black() {
        let g = play(&["a", "b", "a", "c", "g", "d", "g", "e"]);
        assert_eq!(
            g.outcome(),
            Some(Outcome::Win(Side::Black, "quatre jetons alignés"))
        );
    }

    #[test]
    fn both_diagonals() {
        // Blancs : a1 b2 c3 d4 (montante).
        let up = play(&["a", "b", "b", "c", "c", "d", "c", "d", "d", "g", "d"]);
        assert_eq!(
            up.outcome(),
            Some(Outcome::Win(Side::White, "quatre jetons alignés"))
        );
        // Blancs : d1 c2 b3 a4 (descendante).
        let down = play(&["d", "c", "c", "b", "a", "b", "b", "a", "g", "a", "a"]);
        assert_eq!(
            down.outcome(),
            Some(Outcome::Win(Side::White, "quatre jetons alignés"))
        );
    }

    #[test]
    fn full_column_is_illegal() {
        let mut g = play(&["a", "a", "a", "b", "a", "a", "a"]);
        assert_eq!(g.legal_moves().len(), 6);
        assert!(g.play("a").is_err());
        assert!(g.play("h").is_err());
    }

    #[test]
    fn loose_notation_and_board() {
        let g = play(&["d"]);
        assert_eq!(g.resolve(" 3 ").as_deref(), Some("c"));
        assert_eq!(g.resolve("E").as_deref(), Some("e"));
        assert_eq!(g.resolve("8"), None);
        assert_eq!(g.resolve(""), None);
        let board = g.board();
        assert_eq!(board.cells.len(), ROWS * COLS);
        assert_eq!(board.cells[ROWS * COLS - COLS + 3].name, "d1");
        assert!(board.cells[ROWS * COLS - COLS + 3].piece.is_some());
        assert_eq!(
            g.position(),
            "......./......./......./......./......./...W... black"
        );
    }
}
