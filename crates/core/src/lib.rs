//! Moteurs de jeux. Ajouter un jeu : implémenter [`Game`] et l'inscrire dans [`GameKind`].

mod chess;
mod connect4;
mod draughts;
mod kuhn;

pub use chess::Chess;
pub use connect4::Connect4;
pub use draughts::Draughts;
pub use kuhn::Kuhn;
use kuhn::{DEALS, HANDS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    White,
    Black,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::Black => "black",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::White => "Blancs",
            Self::Black => "Noirs",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Win(Side, &'static str),
    Draw(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub side: Side,
    pub glyph: char,
    pub name: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// Nom de la case tel qu'utilisé dans les coups ; vide si la case est injouable.
    pub name: String,
    pub dark: bool,
    pub piece: Option<Piece>,
}

/// Plateau carré, ligne par ligne depuis le haut (côté noir).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub size: usize,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GameError {
    #[error("coup illégal : {0}")]
    IllegalMove(String),
    #[error("position invalide : {0}")]
    BadPosition(String),
}

pub trait Game: Send {
    fn kind(&self) -> GameKind;
    fn turn(&self) -> Side;
    /// Coups légaux dans la notation du jeu ; vide si la partie est finie.
    fn legal_moves(&self) -> Vec<String>;
    fn play(&mut self, mv: &str) -> Result<(), GameError>;
    /// Retrouve le coup légal désigné par une écriture approximative ; `None` si absent
    /// ou ambigu.
    fn resolve(&self, input: &str) -> Option<String>;
    fn outcome(&self) -> Option<Outcome>;
    /// Position courante sérialisée (FEN pour les échecs, FEN FMJD pour les dames).
    fn position(&self) -> String;
    fn board(&self) -> Board;
    /// Coups joués. Avec [`GameKind`], c'est la sérialisation complète de la partie.
    fn history(&self) -> &[String];
    /// Ligne d'état publique (score, manche…), si le jeu en a une.
    fn note(&self) -> Option<String> {
        None
    }
    /// Situation décrite pour un seul joueur, sans l'information qu'il ne doit pas voir.
    /// `None` pour les jeux à information parfaite.
    fn private_view(&self, _side: Side) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameKind {
    Chess,
    Draughts,
    Connect4,
    Kuhn,
}

impl GameKind {
    pub const ALL: [Self; 4] = [Self::Chess, Self::Draughts, Self::Connect4, Self::Kuhn];

    pub fn id(self) -> &'static str {
        match self {
            Self::Chess => "chess",
            Self::Draughts => "draughts",
            Self::Connect4 => "connect4",
            Self::Kuhn => "kuhn",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chess => "Échecs",
            Self::Draughts => "Dames internationales",
            Self::Connect4 => "Puissance 4",
            Self::Kuhn => "Poker de Kuhn",
        }
    }

    pub fn new_game(self) -> Box<dyn Game> {
        match self {
            Self::Chess => Box::new(Chess::default()),
            Self::Draughts => Box::new(Draughts::default()),
            Self::Connect4 => Box::new(Connect4::default()),
            Self::Kuhn => Box::new(Kuhn::default()),
        }
    }

    /// Cases de départ et d'arrivée d'un coup, dans la notation du jeu.
    pub fn endpoints(self, mv: &str) -> (&str, &str) {
        match self {
            Self::Chess => (mv.get(0..2).unwrap_or(""), mv.get(2..4).unwrap_or("")),
            Self::Draughts => {
                let mut squares = mv.split(['-', 'x']);
                let from = squares.next().unwrap_or("");
                (from, squares.next_back().unwrap_or(from))
            }
            // Le coup est une colonne, pas un déplacement entre deux cases.
            Self::Connect4 | Self::Kuhn => (mv, mv),
        }
    }

    /// Nombre de donnes placées en tête de l'historique (0 si le jeu n'en a pas).
    pub fn deals(self) -> usize {
        match self {
            Self::Kuhn => HANDS,
            _ => 0,
        }
    }

    /// Donnes tirées avec `pick(n)`, un entier dans `0..n`. Vide si le jeu n'en a pas.
    pub fn random_opening(self, mut pick: impl FnMut(usize) -> usize) -> Vec<String> {
        (0..self.deals())
            .map(|_| DEALS[pick(DEALS.len()) % DEALS.len()].to_owned())
            .collect()
    }

    /// Ouverture de la manche retour d'une paire classée (couleurs inversées) : au Kuhn,
    /// chaque modèle y reçoit les cartes que l'autre avait eues.
    pub fn mirror_opening(self, opening: &[String]) -> Vec<String> {
        match self {
            Self::Kuhn => opening.iter().map(|d| d.chars().rev().collect()).collect(),
            _ => opening.to_vec(),
        }
    }

    /// Taille des lignes de la feuille de partie (coups de `moves` après les donnes).
    pub fn rounds(self, moves: &[String]) -> Vec<usize> {
        let played = moves.get(self.deals()..).unwrap_or_default();
        match self {
            Self::Kuhn => kuhn::hand_sizes(played),
            _ => std::iter::repeat_n(2, played.len() / 2)
                .chain((played.len() % 2 == 1).then_some(1))
                .collect(),
        }
    }

    pub fn replay<S: AsRef<str>>(self, moves: &[S]) -> Result<Box<dyn Game>, GameError> {
        let mut game = self.new_game();
        for mv in moves {
            game.play(mv.as_ref())?;
        }
        Ok(game)
    }

    pub fn default_max_plies(self) -> u32 {
        match self {
            Self::Chess => 200,
            Self::Draughts => 300,
            Self::Connect4 => 42,
            Self::Kuhn => 25,
        }
    }

    pub fn rules(self) -> &'static str {
        match self {
            Self::Chess => {
                "Échecs (règles FIDE). Coups en notation UCI : case de départ puis case \
                 d'arrivée, roque noté par le déplacement du roi, promotion suffixée par la \
                 lettre de la pièce. \
                 Nulle par pat, triple répétition, règle des 50 coups ou matériel insuffisant."
            }
            Self::Draughts => {
                "Dames internationales 10x10 (règles FMJD). Cases noires numérotées de 1 à 50 ; \
                 les noirs partent de 1-20, les blancs de 31-50 et commencent. Pions : avancent en \
                 diagonale, prennent en avant et en arrière. Dames volantes. La prise est \
                 obligatoire et doit être majoritaire. Notation : cases séparées par « - » pour \
                 un déplacement, par « x » pour une prise (toutes les cases d'arrêt). Perd celui \
                 qui ne peut plus jouer."
            }
            Self::Connect4 => {
                "Puissance 4 : grille de 7 colonnes (a à g, de gauche à droite) et 6 rangées. \
                 Les blancs commencent. Chaque coup dépose un jeton dans une colonne non pleine ; \
                 il tombe sur la case libre la plus basse. Le coup s'écrit par la lettre de la \
                 colonne. Gagne le premier qui aligne quatre jetons (ligne, colonne ou diagonale). \
                 Nulle si la grille est pleine."
            }
            Self::Kuhn => {
                "Poker de Kuhn à deux joueurs, en 5 manches. Trois cartes, J < Q < K ; chaque \
                 manche, une carte par joueur, l'autre carte reste cachée. Chacun mise 1 au \
                 départ (pot de 2). Les blancs parlent d'abord aux manches impaires, les noirs \
                 aux manches paires : check ou bet (miser 1 de plus). Après un check, \
                 l'adversaire peut check (abattage) ou bet ; si le premier a checké puis que \
                 l'autre mise, il doit call (suivre) ou fold (se coucher). Après un bet, \
                 l'adversaire doit call ou fold. Se coucher donne le pot à l'autre ; sinon la \
                 carte la plus haute gagne. Gagne la partie qui a le plus de jetons après les \
                 5 manches. Coups : check, bet, call, fold."
            }
        }
    }

    /// Jeu d'ouvertures fixe des parties classées ; l'index est stocké avec la partie.
    pub fn openings(self) -> &'static [&'static [&'static str]] {
        match self {
            Self::Chess => &[
                &["e2e4", "e7e5", "g1f3", "b8c6"],
                &["e2e4", "c7c5", "g1f3", "d7d6"],
                &["e2e4", "e7e6", "d2d4", "d7d5"],
                &["e2e4", "c7c6", "d2d4", "d7d5"],
                &["d2d4", "d7d5", "c2c4", "e7e6"],
                &["d2d4", "g8f6", "c2c4", "g7g6"],
                &["c2c4", "e7e5", "b1c3", "g8f6"],
                &["g1f3", "d7d5", "g2g3", "g8f6"],
            ],
            Self::Draughts => &[
                &["32-28", "19-23", "28x19", "14x23"],
                &["32-28", "18-23", "38-32", "12-18"],
                &["33-29", "19-23", "35-30", "20-25"],
                &["34-30", "20-25", "40-34", "14-20"],
                &["31-27", "17-22", "37-31", "11-17"],
                &["32-27", "19-23", "34-30", "14-19"],
                &["33-28", "18-22", "39-33", "12-18"],
                &["34-29", "17-21", "40-34", "21-26"],
            ],
            Self::Connect4 => &[
                &["d", "d", "c", "e"],
                &["d", "c", "d", "e"],
                &["c", "d", "e", "d"],
                &["e", "d", "c", "d"],
                &["d", "e", "d", "c"],
                &["b", "d", "f", "d"],
                &["d", "d", "d", "c"],
                &["c", "c", "d", "e"],
            ],
            // Les donnes du Kuhn se tirent à chaque partie : voir `random_opening`.
            Self::Kuhn => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_openings_are_legal() {
        for kind in GameKind::ALL {
            for (i, opening) in kind.openings().iter().enumerate() {
                let game = kind.replay(opening);
                assert!(game.is_ok(), "{} #{i}: {:?}", kind.id(), game.err());
            }
        }
    }

    #[test]
    fn loose_notation_is_resolved() {
        let chess = GameKind::Chess.new_game();
        for (input, expected) in [
            ("e2e4", "e2e4"),
            (" E2-E4 ", "e2e4"),
            ("e4", "e2e4"),
            ("Nf3", "g1f3"),
            ("Cf3", ""),
            ("e5", ""),
            ("", ""),
        ] {
            let found = chess.resolve(input).unwrap_or_default();
            assert_eq!(found, expected, "{input}");
        }
        let black = GameKind::Chess.replay(&["e2e4"]).unwrap();
        assert_eq!(black.resolve("d5").as_deref(), Some("d7d5"));
        let castle = Chess::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        assert_eq!(castle.resolve("O-O").as_deref(), Some("e1g1"));
        assert_eq!(castle.resolve("0-0-0").as_deref(), Some("e1c1"));

        let draughts = GameKind::Draughts.new_game();
        assert_eq!(draughts.resolve("32 - 28").as_deref(), Some("32-28"));
        assert_eq!(draughts.resolve("32x28").as_deref(), Some("32-28"));
        assert_eq!(draughts.resolve("32-1"), None);
        let rafle = Draughts::from_fen("W:W28:B23,13,1").unwrap();
        assert_eq!(rafle.resolve("28x8").as_deref(), Some("28x19x8"));
    }

    #[test]
    fn replay_restores_the_position() {
        for kind in GameKind::ALL {
            let mut game = kind.new_game();
            for _ in 0..20 {
                let Some(mv) = game.legal_moves().into_iter().next() else {
                    break;
                };
                game.play(&mv).unwrap();
            }
            let copy = kind.replay(game.history()).unwrap();
            assert_eq!(copy.position(), game.position());
        }
    }
}
