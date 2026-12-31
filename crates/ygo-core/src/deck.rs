//! Representacao de um deck e suas regras de construcao.

use crate::card::CardId;
use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAIN_MIN: usize = 40;
pub const MAIN_MAX: usize = 60;
pub const EXTRA_MAX: usize = 15;
pub const SIDE_MAX: usize = 15;

/// As tres zonas de uma decklist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    Main,
    Extra,
    Side,
}

impl Zone {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Main => "main deck",
            Self::Extra => "extra deck",
            Self::Side => "side deck",
        }
    }
}

/// Um deck como lista de passcodes, preservando a multiplicidade.
///
/// Guardar repeticoes em vez de um mapa de contagem e proposital: o `.ydk`
/// preserva a ordem, e a simulacao compra de um multiset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deck {
    pub main: Vec<CardId>,
    pub extra: Vec<CardId>,
    pub side: Vec<CardId>,
}

impl Deck {
    pub fn zone(&self, zone: Zone) -> &[CardId] {
        match zone {
            Zone::Main => &self.main,
            Zone::Extra => &self.extra,
            Zone::Side => &self.side,
        }
    }

    pub fn zone_mut(&mut self, zone: Zone) -> &mut Vec<CardId> {
        match zone {
            Zone::Main => &mut self.main,
            Zone::Extra => &mut self.extra,
            Zone::Side => &mut self.side,
        }
    }

    /// Contagem de copias por carta dentro de uma zona.
    pub fn counts(&self, zone: Zone) -> BTreeMap<CardId, usize> {
        let mut map = BTreeMap::new();
        for &id in self.zone(zone) {
            *map.entry(id).or_insert(0) += 1;
        }
        map
    }

    /// Quantas copias de `id` existem no main deck.
    pub fn copies_in_main(&self, id: CardId) -> usize {
        self.main.iter().filter(|&&c| c == id).count()
    }

    pub fn total(&self) -> usize {
        self.main.len() + self.extra.len() + self.side.len()
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Valida tamanhos de zona segundo as regras oficiais.
    ///
    /// O limite de copias nao entra aqui porque depende da banlist, que o nucleo
    /// nao conhece; use [`Deck::validate_copies`] quando tiver a base de cartas.
    pub fn validate_sizes(&self) -> Result<()> {
        if self.main.len() < MAIN_MIN || self.main.len() > MAIN_MAX {
            return Err(CoreError::MainDeckSize {
                found: self.main.len(),
                min: MAIN_MIN,
                max: MAIN_MAX,
            });
        }
        if self.extra.len() > EXTRA_MAX {
            return Err(CoreError::ZoneTooLarge {
                zone: "extra deck",
                found: self.extra.len(),
                max: EXTRA_MAX,
            });
        }
        if self.side.len() > SIDE_MAX {
            return Err(CoreError::ZoneTooLarge {
                zone: "side deck",
                found: self.side.len(),
                max: SIDE_MAX,
            });
        }
        Ok(())
    }

    /// Verifica o limite de copias somando as tres zonas, que e como a regra vale.
    ///
    /// `max_copies` recebe o passcode e devolve quantas copias a banlist permite,
    /// junto do nome para a mensagem de erro.
    pub fn validate_copies<F>(&self, max_copies: F) -> Result<()>
    where
        F: Fn(CardId) -> (String, usize),
    {
        let mut totals: BTreeMap<CardId, usize> = BTreeMap::new();
        for &id in self.main.iter().chain(&self.extra).chain(&self.side) {
            *totals.entry(id).or_insert(0) += 1;
        }
        for (id, found) in totals {
            let (name, max) = max_copies(id);
            if found > max {
                return Err(CoreError::CopyLimit { name, found, max });
            }
        }
        Ok(())
    }
}
