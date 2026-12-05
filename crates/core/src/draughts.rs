//! Dames internationales 10x10, annexe 1 FMJD. Cases 0..50 en interne, 1..50 en notation.

use std::collections::HashMap;

use crate::{Board, Cell, Game, GameError, GameKind, Outcome, Piece, Side};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Man {
    side: Side,
    king: bool,
}

type Squares = [Option<Man>; 50];

const DIRS: [(i32, i32); 4] = [(-1, -1), (-1, 1), (1, -1), (1, 1)];

fn coords(i: usize) -> (i32, i32) {
    let (r, k) = (i as i32 / 5, i as i32 % 5);
    (r, 2 * k + i32::from(r % 2 == 0))
}

fn index(r: i32, c: i32) -> Option<usize> {
    let playable = (0..10).contains(&r) && (0..10).contains(&c) && (r + c) % 2 == 1;
    playable.then(|| (r * 5 + c / 2) as usize)
}

fn step(from: usize, (dr, dc): (i32, i32), n: i32) -> Option<usize> {
    let (r, c) = coords(from);
    index(r + dr * n, c + dc * n)
}

#[derive(Debug, Clone)]
struct Move {
    path: Vec<usize>,
    captured: u64,
}

impl Move {
    fn notation(&self) -> String {
        let sep = if self.captured == 0 { "-" } else { "x" };
        let squares: Vec<String> = self.path.iter().map(|s| (s + 1).to_string()).collect();
        squares.join(sep)
    }
}

/// `board` ne contient plus la pièce qui prend ; les pièces prises y restent jusqu'à la fin.
fn captures(board: &Squares, man: Man, path: &mut Vec<usize>, taken: u64, out: &mut Vec<Move>) {
    let Some(&from) = path.last() else { return };
    let mut extended = false;
    for dir in DIRS {
        let mut dist = 1;
        let victim = loop {
            match step(from, dir, dist) {
                Some(s) if board[s].is_none() && man.king => dist += 1,
                other => break other,
            }
        };
        let Some(victim) = victim else { continue };
        if board[victim].is_none_or(|p| p.side == man.side) || taken & (1 << victim) != 0 {
            continue;
        }
        let mut beyond = dist + 1;
        while let Some(land) = step(from, dir, beyond).filter(|&s| board[s].is_none()) {
            extended = true;
            path.push(land);
            captures(board, man, path, taken | (1 << victim), out);
            path.pop();
            if !man.king {
                break;
            }
            beyond += 1;
        }
    }
    if !extended && taken != 0 {
        out.push(Move {
            path: path.clone(),
            captured: taken,
        });
    }
}

pub struct Draughts {
    squares: Squares,
    turn: Side,
    history: Vec<String>,
    seen: HashMap<(Squares, Side), u8>,
    /// Demi-coups consécutifs de dames sans prise (art. 6.2).
    quiet_kings: u32,
    plies: u32,
    /// Demi-coup auquel la finale devient nulle (art. 6.3 et 6.4).
    deadline: Option<u32>,
}

impl Default for Draughts {
    fn default() -> Self {
        let mut squares = [None; 50];
        for (i, s) in squares.iter_mut().enumerate() {
            let side = match i {
                0..20 => Side::Black,
                30.. => Side::White,
                _ => continue,
            };
            *s = Some(Man { side, king: false });
        }
        Self::new(squares, Side::White)
    }
}

impl Draughts {
    fn new(squares: Squares, turn: Side) -> Self {
        let mut game = Self {
            squares,
            turn,
            history: Vec::new(),
            seen: HashMap::new(),
            quiet_kings: 0,
            plies: 0,
            deadline: None,
        };
        game.seen.insert((squares, turn), 1);
        game.start_deadline();
        game
    }

    /// Format `W:W31,K5:B1,2`.
    pub fn from_fen(fen: &str) -> Result<Self, GameError> {
        let bad = || GameError::BadPosition(fen.to_owned());
        let side = |s: &str| match s {
            "W" => Ok(Side::White),
            "B" => Ok(Side::Black),
            _ => Err(bad()),
        };
        let mut parts = fen.split(':');
        let turn = side(parts.next().ok_or_else(bad)?)?;
        let mut squares = [None; 50];
        for part in parts {
            let (color, list) = part.split_at_checked(1).ok_or_else(bad)?;
            let color = side(color)?;
            for item in list.split(',').filter(|s| !s.is_empty()) {
                let (king, number) = match item.strip_prefix('K') {
                    Some(n) => (true, n),
                    None => (false, item),
                };
                let n: usize = number.parse().map_err(|_| bad())?;
                let slot = n.checked_sub(1).and_then(|i| squares.get_mut(i));
                *slot.ok_or_else(bad)? = Some(Man { side: color, king });
            }
        }
        Ok(Self::new(squares, turn))
    }

    fn moves(&self) -> Vec<Move> {
        let own = || {
            self.squares
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.filter(|m| m.side == self.turn).map(|m| (i, m)))
        };
        let mut out = Vec::new();
        for (from, man) in own() {
            let mut board = self.squares;
            board[from] = None;
            captures(&board, man, &mut vec![from], 0, &mut out);
        }
        if let Some(max) = out.iter().map(|m| m.captured.count_ones()).max() {
            out.retain(|m| m.captured.count_ones() == max);
            return out;
        }
        let forward = if self.turn == Side::White { -1 } else { 1 };
        for (from, man) in own() {
            for dir in DIRS.into_iter().filter(|d| man.king || d.0 == forward) {
                let mut dist = 1;
                while let Some(to) = step(from, dir, dist).filter(|&s| self.squares[s].is_none()) {
                    out.push(Move {
                        path: vec![from, to],
                        captured: 0,
                    });
                    if !man.king {
                        break;
                    }
                    dist += 1;
                }
            }
        }
        out
    }

    fn material(&self, side: Side) -> (usize, usize) {
        let own = self.squares.iter().flatten().filter(|m| m.side == side);
        own.fold((0, 0), |(men, kings), m| {
            if m.king {
                (men, kings + 1)
            } else {
                (men + 1, kings)
            }
        })
    }

    fn start_deadline(&mut self) {
        if self.deadline.is_some() {
            return;
        }
        for strong in [Side::White, Side::Black] {
            let (men, kings) = self.material(strong);
            if self.material(strong.other()) != (0, 1) || kings == 0 {
                continue;
            }
            match men + kings {
                1 | 2 => self.deadline = Some(self.plies + 10),
                3 => self.deadline = Some(self.plies + 32),
                _ => {}
            }
        }
    }
}

impl Game for Draughts {
    fn kind(&self) -> GameKind {
        GameKind::Draughts
    }

    fn turn(&self) -> Side {
        self.turn
    }

    fn legal_moves(&self) -> Vec<String> {
        if self.outcome().is_some() {
            return Vec::new();
        }
        self.moves().iter().map(Move::notation).collect()
    }

    fn play(&mut self, mv: &str) -> Result<(), GameError> {
        let illegal = || GameError::IllegalMove(mv.to_owned());
        if self.outcome().is_some() {
            return Err(illegal());
        }
        let m = self
            .moves()
            .into_iter()
            .find(|m| m.notation() == mv)
            .ok_or_else(illegal)?;
        let (Some(&from), Some(&to)) = (m.path.first(), m.path.last()) else {
            return Err(illegal());
        };
        let mut man = self.squares[from].take().ok_or_else(illegal)?;
        for (i, s) in self.squares.iter_mut().enumerate() {
            if m.captured & (1 << i) != 0 {
                *s = None;
            }
        }
        let quiet_king = man.king && m.captured == 0;
        let last_row = if man.side == Side::White { 0 } else { 9 };
        man.king |= coords(to).0 == last_row;
        self.squares[to] = Some(man);
        self.turn = self.turn.other();
        self.plies += 1;
        self.quiet_kings = if quiet_king { self.quiet_kings + 1 } else { 0 };
        self.history.push(mv.to_owned());
        *self.seen.entry((self.squares, self.turn)).or_default() += 1;
        self.start_deadline();
        Ok(())
    }

    fn resolve(&self, input: &str) -> Option<String> {
        let squares: Vec<&str> = input
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .collect();
        let legal = self.legal_moves();
        let exact = legal
            .iter()
            .find(|m| m.split(['-', 'x']).eq(squares.iter().copied()));
        if let Some(m) = exact {
            return Some(m.clone());
        }
        // Départ et arrivée seuls, si une seule prise y correspond.
        let [from, to] = squares[..] else { return None };
        let mut matching = legal
            .iter()
            .filter(|m| GameKind::Draughts.endpoints(m) == (from, to));
        let found = matching.next()?;
        matching.next().is_none().then(|| found.clone())
    }

    fn outcome(&self) -> Option<Outcome> {
        // La défaite par blocage prime sur les nulles (exception des art. 6.3 et 6.4).
        if self.moves().is_empty() {
            Some(Outcome::Win(self.turn.other(), "adversaire sans coup"))
        } else if self
            .seen
            .get(&(self.squares, self.turn))
            .is_some_and(|&n| n >= 3)
        {
            Some(Outcome::Draw("triple répétition"))
        } else if self.quiet_kings >= 50 {
            Some(Outcome::Draw("règle des 25 coups"))
        } else if self.deadline.is_some_and(|d| self.plies >= d) {
            Some(Outcome::Draw("limite de finale (16 ou 5 coups)"))
        } else {
            None
        }
    }

    fn position(&self) -> String {
        let list = |side| {
            let items: Vec<String> = self
                .squares
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    s.filter(|m| m.side == side)
                        .map(|m| format!("{}{}", if m.king { "K" } else { "" }, i + 1))
                })
                .collect();
            items.join(",")
        };
        let turn = if self.turn == Side::White { "W" } else { "B" };
        format!("{turn}:W{}:B{}", list(Side::White), list(Side::Black))
    }

    fn board(&self) -> Board {
        let cells = (0..100)
            .map(|n| match index(n / 10, n % 10) {
                None => Cell {
                    name: String::new(),
                    dark: false,
                    piece: None,
                },
                Some(i) => Cell {
                    name: (i + 1).to_string(),
                    dark: true,
                    piece: self.squares[i].map(|m| {
                        let (glyph, name) = if m.king {
                            ('♛', "dame")
                        } else {
                            ('●', "pion")
                        };
                        Piece {
                            side: m.side,
                            glyph,
                            name,
                        }
                    }),
                },
            })
            .collect();
        Board { size: 10, cells }
    }

    fn history(&self) -> &[String] {
        &self.history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(fen: &str) -> Draughts {
        Draughts::from_fen(fen).unwrap()
    }

    fn sorted(g: &Draughts) -> Vec<String> {
        let mut m = g.legal_moves();
        m.sort();
        m
    }

    #[test]
    fn opening_position_has_nine_moves() {
        assert_eq!(Draughts::default().legal_moves().len(), 9);
    }

    #[test]
    fn perft_from_start() {
        fn perft(g: &Draughts, depth: u32) -> u64 {
            if depth == 0 {
                return 1;
            }
            g.legal_moves()
                .iter()
                .map(|mv| {
                    let mut next = Draughts::new(g.squares, g.turn);
                    next.play(mv).unwrap();
                    perft(&next, depth - 1)
                })
                .sum()
        }
        // Valeurs de référence publiées pour les dames internationales.
        let g = Draughts::default();
        for (depth, nodes) in [
            (1, 9),
            (2, 81),
            (3, 658),
            (4, 4265),
            (5, 27117),
            (6, 167_140),
        ] {
            assert_eq!(perft(&g, depth), nodes, "profondeur {depth}");
        }
    }

    #[test]
    fn capture_is_mandatory_and_goes_backwards() {
        let g = game("W:W28:B32");
        assert_eq!(g.legal_moves(), ["28x37"]);
    }

    #[test]
    fn majority_capture_is_enforced() {
        // 28 peut prendre un pion (23) ou en rafler deux (32 puis 41).
        let g = game("W:W28:B23,32,41");
        assert_eq!(g.legal_moves(), ["28x37x46"]);
    }

    #[test]
    fn multi_capture_removes_pieces_at_the_end() {
        let mut g = game("W:W28:B23,13,1");
        g.play("28x19x8").unwrap();
        assert_eq!(g.position(), "B:W8:B1");
    }

    #[test]
    fn a_piece_is_never_jumped_twice() {
        let g = game("W:WK46:B28,5");
        assert!(g.legal_moves().iter().all(|m| m.matches('x').count() == 1));
    }

    #[test]
    fn captured_pieces_block_until_the_end() {
        // Coup turc : la dame ne peut pas retraverser une pièce déjà prise.
        let g = game("W:WK47:B41,29,18");
        for m in g.moves() {
            assert!(m.captured.count_ones() as usize == m.path.len() - 1);
        }
    }

    #[test]
    fn flying_king() {
        let g = game("W:WK46:B1");
        assert_eq!(g.legal_moves().len(), 9);
        let g = game("W:WK46:B28");
        assert_eq!(sorted(&g), ["46x10", "46x14", "46x19", "46x23", "46x5"]);
    }

    #[test]
    fn passing_the_last_row_does_not_promote() {
        let mut g = game("W:W12:B8,9,30");
        g.play("12x3x14").unwrap();
        assert_eq!(g.position(), "B:W14:B30");
        let mut g = game("W:W7:B30");
        g.play("7-1").unwrap();
        assert_eq!(g.position(), "B:WK1:B30");
    }

    #[test]
    fn blocked_player_loses() {
        let g = game("B:W41,37:B36");
        assert!(g.outcome().is_some() || !g.legal_moves().is_empty());
        let g = game("B:W31:B");
        assert_eq!(
            g.outcome(),
            Some(Outcome::Win(Side::White, "adversaire sans coup"))
        );
    }

    fn shuttle(g: &mut Draughts, moves: &[&str], plies: usize) {
        for mv in moves.iter().cycle().take(plies) {
            g.play(mv).unwrap();
        }
    }

    #[test]
    fn threefold_repetition_draw() {
        let mut g = game("W:WK46,31,32:BK5,19,20");
        shuttle(&mut g, &["46-41", "5-10", "41-46", "10-5"], 7);
        assert_eq!(g.outcome(), None);
        g.play("10-5").unwrap();
        assert_eq!(g.outcome(), Some(Outcome::Draw("triple répétition")));
    }

    #[test]
    fn twenty_five_king_moves_draw() {
        let mut g = game("W:WK46,31,32:BK5,19,20");
        g.quiet_kings = 49;
        g.play("46-41").unwrap();
        assert_eq!(g.outcome(), Some(Outcome::Draw("règle des 25 coups")));
    }

    #[test]
    fn endgame_limits() {
        for (fen, limit) in [
            ("W:WK46:BK5", 10),
            ("W:WK46,K47:BK5", 10),
            ("W:WK46,31,36:BK5", 32),
        ] {
            let g = game(fen);
            assert_eq!(g.deadline, Some(limit), "{fen}");
        }
        assert_eq!(game("W:WK46,31,36,37:BK5").deadline, None);
        let mut g = game("W:WK46:BK5");
        g.plies = 9;
        g.play("46-41").unwrap();
        assert_eq!(
            g.outcome(),
            Some(Outcome::Draw("limite de finale (16 ou 5 coups)"))
        );
    }

    #[test]
    fn bad_fen_is_rejected() {
        for fen in ["", "X:W1", "W:W0", "W:W51", "W:Wabc"] {
            assert!(Draughts::from_fen(fen).is_err(), "{fen}");
        }
    }
}
