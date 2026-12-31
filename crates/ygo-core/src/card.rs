//! Modelo de dominio de uma carta.

use serde::{Deserialize, Serialize};

/// Passcode de 8 digitos que identifica a carta. E a chave usada no formato `.ydk`.
pub type CardId = u32;

/// A categoria maior da carta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Supertype {
    Monster,
    Spell,
    Trap,
}

/// A moldura da carta. Determina, entre outras coisas, se ela vive no main ou no extra deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frame {
    Normal,
    Effect,
    Ritual,
    Fusion,
    Synchro,
    Xyz,
    Link,
    Pendulum,
    Spell,
    Trap,
    Token,
    Skill,
}

impl Frame {
    /// Cartas de extra deck: fusion, synchro, xyz e link.
    ///
    /// Pendulum e deliberadamente excluido: pendulos sao cartas de main deck
    /// que apenas transitam pelo extra quando destruidos.
    pub const fn is_extra_deck(self) -> bool {
        matches!(self, Self::Fusion | Self::Synchro | Self::Xyz | Self::Link)
    }
}

/// Atributo de um monstro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Attribute {
    Dark,
    Light,
    Earth,
    Water,
    Fire,
    Wind,
    Divine,
}

/// Uma carta, como o nucleo precisa dela.
///
/// Os campos opcionais refletem o dominio: so monstro tem nivel e ATK,
/// e nem toda carta pertence a um arquetipo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: CardId,
    pub name: String,
    pub supertype: Supertype,
    pub frame: Frame,
    /// Texto de efeito. E a materia-prima da classificacao heuristica.
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub archetype: Option<String>,
    #[serde(default)]
    pub attribute: Option<Attribute>,
    /// Tipo/raca do monstro: "Spellcaster", "Dragon", etc.
    #[serde(default)]
    pub race: Option<String>,
    /// Nivel, rank ou rating de link.
    #[serde(default)]
    pub level: Option<u8>,
    #[serde(default)]
    pub atk: Option<i32>,
    /// Link monsters nao tem DEF.
    #[serde(default)]
    pub def: Option<i32>,
    /// Quantas copias a banlist vigente permite. `None` significa ilimitado (3).
    #[serde(default)]
    pub limit: Option<u8>,
}

impl Card {
    /// Quantas copias deste card sao permitidas. Default 3 quando nao ha restricao.
    pub fn max_copies(&self) -> usize {
        self.limit.unwrap_or(3) as usize
    }

    pub fn is_monster(&self) -> bool {
        self.supertype == Supertype::Monster
    }

    pub fn belongs_to_extra_deck(&self) -> bool {
        self.frame.is_extra_deck()
    }

    /// Texto normalizado para casar padroes: minusculo e com espacos colapsados.
    pub fn normalized_desc(&self) -> String {
        self.desc
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
}
