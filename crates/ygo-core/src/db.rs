//! Base de cartas em memoria.
//!
//! O nucleo nao faz I/O: quem busca o JSON e popula isto e a crate `ygo-data`.
//! Essa separacao e o que permite testar toda a analise sem rede.

use crate::card::{Card, CardId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Indice de passcode para carta.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CardDb {
    cards: HashMap<CardId, Card>,
}

impl CardDb {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, card: Card) {
        self.cards.insert(card.id, card);
    }

    pub fn get(&self, id: CardId) -> Option<&Card> {
        self.cards.get(&id)
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Card> {
        self.cards.values()
    }

    /// Quais passcodes do deck nao estao na base.
    ///
    /// Acontece com carta nova, alt art ou passcode digitado errado; o CLI
    /// avisa em vez de analisar um deck pela metade em silencio.
    pub fn missing<'a, I: IntoIterator<Item = &'a CardId>>(&self, ids: I) -> Vec<CardId> {
        let mut missing: Vec<CardId> = ids
            .into_iter()
            .copied()
            .filter(|id| !self.cards.contains_key(id))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        missing
    }
}

impl FromIterator<Card> for CardDb {
    fn from_iter<I: IntoIterator<Item = Card>>(iter: I) -> Self {
        Self {
            cards: iter.into_iter().map(|c| (c.id, c)).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Frame, Supertype};

    fn carta(id: CardId) -> Card {
        Card {
            id,
            name: format!("Carta {id}"),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: String::new(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit: None,
        }
    }

    #[test]
    fn guarda_e_recupera() {
        let db: CardDb = (1..=3).map(carta).collect();
        assert_eq!(db.len(), 3);
        assert_eq!(db.get(2).unwrap().name, "Carta 2");
        assert!(db.get(99).is_none());
    }

    #[test]
    fn missing_lista_ordenado_e_sem_repeticao() {
        let db: CardDb = (1..=3).map(carta).collect();
        assert_eq!(db.missing(&[1, 9, 7, 9, 2]), vec![7, 9]);
    }

    #[test]
    fn missing_vazio_quando_tudo_existe() {
        let db: CardDb = (1..=3).map(carta).collect();
        assert!(db.missing(&[1, 2, 3]).is_empty());
    }
}
