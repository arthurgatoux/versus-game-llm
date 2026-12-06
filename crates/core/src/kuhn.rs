use crate::{Board, Cell, Game, GameError, GameKind, Outcome, Piece, Side};

/// Les six distributions possibles : carte des blancs, puis carte des noirs.
pub const DEALS: [&str; 6] = ["JQ", "JK", "QJ", "QK", "KJ", "KQ"];
/// Nombre de manches d'une partie.
pub const HANDS: usize = 5;

/// Poker de Kuhn en [`HANDS`] manches : trois cartes (J < Q < K), une par joueur, une mise de
/// départ de 1 par manche. Les [`HANDS`] premiers « coups » de l'historique sont les donnes
/// (tirées par l'appelant) ; les suivants sont `check`, `bet`, `call` ou `fold`. Les blancs
/// parlent en premier aux manches impaires, les noirs aux manches paires.
#[derive(Default)]
pub struct Kuhn {
    history: Vec<String>,
}

fn finished(hand: &[String]) -> bool {
    match hand {
        [.., last] if last == "fold" || last == "call" => true,
        [a, b] => a == "check" && b == "check",
        _ => false,
    }
}

/// Taille de chaque manche dans une suite d'actions, la dernière pouvant être inachevée.
pub fn hand_sizes(actions: &[String]) -> Vec<usize> {
    let mut sizes = Vec::new();
    let mut start = 0;
    for end in 1..=actions.len() {
        if finished(&actions[start..end]) {
            sizes.push(end - start);
            start = end;
        }
    }
    if start < actions.len() {
        sizes.push(actions.len() - start);
    }
    sizes
}

fn rank(card: char) -> u8 {
    match card {
        'J' => 0,
        'Q' => 1,
        _ => 2,
    }
}

fn first_actor(hand: usize) -> Side {
    if hand.is_multiple_of(2) {
        Side::White
    } else {
        Side::Black
    }
}

struct Settled {
    winner: Side,
    chips: i32,
    showdown: bool,
}

impl Kuhn {
    fn dealt(&self) -> bool {
        self.history.len() >= HANDS
    }

    fn actions(&self) -> &[String] {
        self.history.get(HANDS..).unwrap_or_default()
    }

    /// Manches terminées, dans l'ordre, puis la manche en cours (éventuellement vide).
    fn hands(&self) -> (Vec<&[String]>, &[String]) {
        let actions = self.actions();
        let mut done = Vec::new();
        let mut start = 0;
        for end in 1..=actions.len() {
            if finished(&actions[start..end]) {
                done.push(&actions[start..end]);
                start = end;
            }
        }
        (done, &actions[start..])
    }

    fn cards(&self, hand: usize) -> Option<(char, char)> {
        let mut chars = self.history.get(hand)?.chars();
        Some((chars.next()?, chars.next()?))
    }

    fn settle(&self, index: usize, hand: &[String]) -> Option<Settled> {
        let (white, black) = self.cards(index)?;
        let last = hand.last()?;
        if last == "fold" {
            let folder = if hand.len().is_multiple_of(2) {
                first_actor(index).other()
            } else {
                first_actor(index)
            };
            return Some(Settled {
                winner: folder.other(),
                chips: 1,
                showdown: false,
            });
        }
        let winner = if rank(white) > rank(black) {
            Side::White
        } else {
            Side::Black
        };
        let raised = hand.iter().any(|a| a == "bet");
        Some(Settled {
            winner,
            chips: if raised { 2 } else { 1 },
            showdown: true,
        })
    }

    /// Jetons gagnés par les blancs (négatif : perdus) sur les manches terminées.
    fn net(&self) -> i32 {
        let (done, _) = self.hands();
        done.iter()
            .enumerate()
            .filter_map(|(i, h)| self.settle(i, h))
            .map(|s| {
                if s.winner == Side::White {
                    s.chips
                } else {
                    -s.chips
                }
            })
            .sum()
    }

    fn over(&self) -> bool {
        self.dealt() && self.hands().0.len() >= HANDS
    }
}

impl Game for Kuhn {
    fn kind(&self) -> GameKind {
        GameKind::Kuhn
    }

    fn turn(&self) -> Side {
        if !self.dealt() {
            return Side::White;
        }
        let (done, current) = self.hands();
        if current.len().is_multiple_of(2) {
            first_actor(done.len())
        } else {
            first_actor(done.len()).other()
        }
    }

    fn legal_moves(&self) -> Vec<String> {
        let names: &[&str] = if !self.dealt() {
            &DEALS
        } else if self.over() {
            &[]
        } else if self.hands().1.last().is_some_and(|a| a == "bet") {
            &["call", "fold"]
        } else {
            &["check", "bet"]
        };
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    fn play(&mut self, mv: &str) -> Result<(), GameError> {
        if !self.legal_moves().iter().any(|m| m == mv) {
            return Err(GameError::IllegalMove(mv.to_owned()));
        }
        self.history.push(mv.to_owned());
        Ok(())
    }

    fn resolve(&self, input: &str) -> Option<String> {
        let word = input.trim().to_lowercase();
        let legal = self.legal_moves();
        let wanted = match word.as_str() {
            "pass" | "passe" | "p" => legal.iter().find(|m| *m == "check" || *m == "fold"),
            "b" | "mise" | "miser" => legal.iter().find(|m| *m == "bet"),
            "suivre" | "suit" | "c" => legal.iter().find(|m| *m == "call"),
            _ => legal.iter().find(|m| **m == word),
        };
        wanted.cloned()
    }

    fn outcome(&self) -> Option<Outcome> {
        if !self.over() {
            return None;
        }
        Some(match self.net() {
            n if n > 0 => Outcome::Win(Side::White, "plus de jetons"),
            n if n < 0 => Outcome::Win(Side::Black, "plus de jetons"),
            _ => Outcome::Draw("égalité de jetons"),
        })
    }

    /// Donnes puis actions, par exemple « JQ KJ … check bet ».
    fn position(&self) -> String {
        self.history.join(" ")
    }

    fn board(&self) -> Board {
        let hand = self.hands().0.len().min(HANDS - 1);
        let cards = self.cards(hand).filter(|_| self.dealt());
        let cell = |side: Side, name: &str, card: Option<char>| Cell {
            name: name.to_owned(),
            dark: side == Side::Black,
            piece: card.map(|glyph| Piece {
                side,
                glyph,
                name: "carte",
            }),
        };
        Board {
            size: 2,
            cells: vec![
                cell(Side::White, "blancs", cards.map(|c| c.0)),
                cell(Side::Black, "noirs", cards.map(|c| c.1)),
            ],
        }
    }

    fn history(&self) -> &[String] {
        &self.history
    }

    fn note(&self) -> Option<String> {
        if !self.dealt() {
            return None;
        }
        let net = self.net();
        let hand = (self.hands().0.len() + 1).min(HANDS);
        Some(format!(
            "Manche {hand} / {HANDS} · jetons : Blancs {net:+}, Noirs {:+}",
            -net
        ))
    }

    fn private_view(&self, side: Side) -> Option<String> {
        if !self.dealt() {
            return None;
        }
        let (done, current) = self.hands();
        let index = done.len().min(HANDS - 1);
        let (white, black) = self.cards(index)?;
        let own = if side == Side::White { white } else { black };
        let pot = 2 + current
            .iter()
            .filter(|a| *a == "bet" || *a == "call")
            .count();
        let past: Vec<String> = done
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let s = self.settle(i, h)?;
                let (w, b) = self.cards(i)?;
                let shown = if s.showdown {
                    format!(" (cartes : Blancs {w}, Noirs {b})")
                } else {
                    String::new()
                };
                Some(format!(
                    "manche {} : {} ; {} gagnent {}{shown}",
                    i + 1,
                    h.join(", "),
                    s.winner.label(),
                    s.chips
                ))
            })
            .collect();
        let net = if side == Side::White {
            self.net()
        } else {
            -self.net()
        };
        Some(format!(
            "Manche {} sur {HANDS}. Ta carte : {own} (celle de l'adversaire est cachée).\n\
             Pot : {pot}\nActions de cette manche : {}\nTes jetons depuis le début : {net:+}\n\
             Manches passées : {}",
            index + 1,
            if current.is_empty() {
                "aucune".to_owned()
            } else {
                current.join(", ")
            },
            if past.is_empty() {
                "aucune".to_owned()
            } else {
                past.join(" | ")
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEALT: [&str; HANDS] = ["JQ", "KJ", "QK", "JK", "QJ"];

    fn play(actions: &[&str]) -> Kuhn {
        let mut g = Kuhn::default();
        for mv in DEALT.iter().chain(actions) {
            g.play(mv).unwrap();
        }
        g
    }

    #[test]
    fn deals_come_first() {
        let mut g = Kuhn::default();
        assert_eq!(g.legal_moves().len(), 6);
        assert!(g.play("check").is_err());
        for d in DEALT {
            g.play(d).unwrap();
        }
        assert_eq!(g.legal_moves(), ["check", "bet"]);
        assert!(g.play("JK").is_err());
    }

    #[test]
    fn first_actor_alternates_and_hands_settle() {
        // Manche 1 (JQ, blancs d'abord) : check, bet, call -> les noirs gagnent 2.
        let g = play(&["check", "bet", "call"]);
        assert_eq!(g.net(), -2);
        // Manche 2 (KJ) : les noirs parlent d'abord.
        assert_eq!(g.turn(), Side::Black);
        let g = play(&["check", "bet", "call", "bet", "fold"]);
        // Manche 2 : les noirs misent, les blancs se couchent (noirs +1).
        assert_eq!(g.net(), -3);
        assert_eq!(g.turn(), Side::White); // manche 3
    }

    #[test]
    fn hand_sizes_split_hands() {
        let a: Vec<String> = ["check", "check", "bet", "fold", "check", "bet"]
            .map(String::from)
            .into();
        assert_eq!(hand_sizes(&a), [2, 2, 2]);
    }

    #[test]
    fn match_ends_after_the_last_hand() {
        // Chaque manche : check, check (showdown, 1 jeton au plus fort).
        let mut g = play(&["check", "check"].repeat(HANDS));
        // JQ noirs, KJ blancs, QK noirs, JK noirs, QJ blancs : noirs 3 - blancs 2.
        assert_eq!(
            g.outcome(),
            Some(Outcome::Win(Side::Black, "plus de jetons"))
        );
        assert!(g.legal_moves().is_empty());
        assert!(g.play("check").is_err());
        let copy = GameKind::Kuhn.replay(g.history()).unwrap();
        assert_eq!(copy.position(), g.position());
    }

    #[test]
    fn tie_is_a_draw() {
        // Blancs : +1, +1, -2, -1, +1 = 0.
        let g = play(&[
            "bet", "fold", "check", "bet", "fold", "check", "bet", "call", "bet", "fold", "bet",
            "fold",
        ]);
        assert_eq!(g.net(), 0);
        assert_eq!(g.outcome(), Some(Outcome::Draw("égalité de jetons")));
    }

    #[test]
    fn private_view_hides_the_other_card() {
        let g = play(&["check"]);
        let view = g.private_view(Side::Black).unwrap();
        assert!(view.contains("Ta carte : Q"), "{view}");
        // Ni la carte des blancs ni les donnes à venir (K) ne doivent apparaître.
        assert!(!view.contains('J') && !view.contains('K'), "{view}");
    }

    #[test]
    fn loose_notation() {
        let g = play(&["bet"]);
        assert_eq!(g.resolve("Fold").as_deref(), Some("fold"));
        assert_eq!(g.resolve("passe").as_deref(), Some("fold"));
        assert_eq!(g.resolve("check"), None);
        assert_eq!(play(&[]).resolve("pass").as_deref(), Some("check"));
    }
}
