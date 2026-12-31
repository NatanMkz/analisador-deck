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
    /// Indice por nome normalizado. Existe porque a importacao por lista
    /// textual so tem o nome, e varrer todas as cartas a cada busca seria
    /// quadratico num deck de 60.
    by_name: HashMap<String, CardId>,
}

impl CardDb {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, card: Card) {
        self.by_name.insert(normalize_name(&card.name), card.id);
        self.cards.insert(card.id, card);
    }

    /// Busca pelo nome, ignorando caixa, acentuacao tipografica e
    /// espacos repetidos.
    ///
    /// O texto exportado pelo YGOPRODeck usa aspas e tracos tipograficos
    /// em parte do acervo (`Maxx \"C\"`, `Assault Blackwing - ...`), e
    /// comparar byte a byte falharia em silencio nessas cartas.
    pub fn get_by_name(&self, name: &str) -> Option<&Card> {
        let id = self.by_name.get(&normalize_name(name))?;
        self.cards.get(id)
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
        // Passa por `insert` para o indice de nomes ser montado junto.
        let mut db = Self::default();
        for card in iter {
            db.insert(card);
        }
        db
    }
}

/// Normaliza um nome de carta para comparacao.
///
/// Converte aspas e tracos tipograficos para ASCII, colapsa espacos e baixa a
/// caixa. Isso e o bastante para casar o que o YGOPRODeck exporta com o que a
/// API devolve, sem precisar de normalizacao Unicode completa.
pub fn normalize_name(name: &str) -> String {
    let trocado: String = name
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{00A0}' => ' ',
            outro => outro,
        })
        .collect();
    trocado
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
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
