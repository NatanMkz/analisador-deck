//! O formato que a YGOPRODeck devolve, e a traducao para o dominio do nucleo.
//!
//! Este modulo existe para isolar o nucleo do JSON de terceiros: se a API mudar,
//! muda aqui, e `ygo-core` nao fica sabendo.

use serde::Deserialize;
use ygo_core::card::{Attribute, Card, Frame, Supertype};

/// Uma carta como a API entrega.
#[derive(Debug, Clone, Deserialize)]
pub struct ApiCard {
    pub id: u32,
    pub name: String,
    /// "Effect Monster", "Spell Card", "Link Monster", etc.
    #[serde(rename = "type")]
    pub card_type: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub archetype: Option<String>,
    #[serde(default)]
    pub attribute: Option<String>,
    #[serde(default)]
    pub race: Option<String>,
    #[serde(default)]
    pub level: Option<u8>,
    /// Link monsters usam `linkval` no lugar de `level`.
    #[serde(default)]
    pub linkval: Option<u8>,
    #[serde(default)]
    pub atk: Option<i32>,
    #[serde(default)]
    pub def: Option<i32>,
    #[serde(default)]
    pub banlist_info: Option<BanlistInfo>,
    /// Arte alternativa tem passcode proprio; e por aqui que resolvemos isso.
    #[serde(default)]
    pub card_images: Vec<CardImage>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BanlistInfo {
    #[serde(default)]
    pub ban_tcg: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CardImage {
    pub id: u32,
}

/// O envelope da resposta.
#[derive(Debug, Deserialize)]
pub struct ApiResponse {
    #[serde(default)]
    pub data: Vec<ApiCard>,
}

impl ApiCard {
    /// Todos os passcodes sob os quais esta carta pode aparecer num `.ydk`.
    ///
    /// Decklists costumam referenciar a arte alternativa, cujo id difere do
    /// id canonico; sem isto a carta apareceria como "desconhecida".
    pub fn all_ids(&self) -> Vec<u32> {
        let mut ids = vec![self.id];
        ids.extend(self.card_images.iter().map(|i| i.id));
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// O passcode da impressao original.
    ///
    /// Nao da para usar o campo `id` da resposta: o YGOPRODeck devolve o
    /// registro de uma arte ou de outra dependendo da consulta. A mesma
    /// Ghost Ogre & Snow Rabbit vem como 59438930 numa busca por nome isolada
    /// e como 59438931 (arte alternativa) quando o nome vai num lote. E
    /// `card_images` nao vem ordenado, entao nem o primeiro elemento serve.
    ///
    /// O menor passcode e o da impressao original, porque as artes
    /// alternativas recebem numeracao posterior. Numa consulta por `id` a
    /// propria API ja filtra `card_images` para a arte pedida, entao o menor
    /// continua sendo o passcode que o usuario escreveu — a escolha dele e
    /// preservada.
    pub fn canonical_id(&self) -> u32 {
        self.all_ids().into_iter().min().unwrap_or(self.id)
    }

    fn supertype(&self) -> Supertype {
        let t = self.card_type.to_lowercase();
        if t.contains("spell") {
            Supertype::Spell
        } else if t.contains("trap") {
            Supertype::Trap
        } else {
            Supertype::Monster
        }
    }

    /// Deduz a moldura a partir da string de tipo.
    ///
    /// A ordem importa: "Pendulum Effect Fusion Monster" e uma fusao, nao um
    /// pendulo, entao as molduras de extra deck sao testadas primeiro.
    fn frame(&self) -> Frame {
        let t = self.card_type.to_lowercase();
        if t.contains("fusion") {
            Frame::Fusion
        } else if t.contains("synchro") {
            Frame::Synchro
        } else if t.contains("xyz") {
            Frame::Xyz
        } else if t.contains("link") {
            Frame::Link
        } else if t.contains("ritual") {
            Frame::Ritual
        } else if t.contains("pendulum") {
            Frame::Pendulum
        } else if t.contains("spell") {
            Frame::Spell
        } else if t.contains("trap") {
            Frame::Trap
        } else if t.contains("token") {
            Frame::Token
        } else if t.contains("skill") {
            Frame::Skill
        } else if t.contains("normal") {
            Frame::Normal
        } else {
            Frame::Effect
        }
    }

    fn attribute(&self) -> Option<Attribute> {
        match self.attribute.as_deref()?.to_uppercase().as_str() {
            "DARK" => Some(Attribute::Dark),
            "LIGHT" => Some(Attribute::Light),
            "EARTH" => Some(Attribute::Earth),
            "WATER" => Some(Attribute::Water),
            "FIRE" => Some(Attribute::Fire),
            "WIND" => Some(Attribute::Wind),
            "DIVINE" => Some(Attribute::Divine),
            _ => None,
        }
    }

    /// Converte a banlist textual em numero de copias permitidas.
    fn limit(&self) -> Option<u8> {
        match self.banlist_info.as_ref()?.ban_tcg.as_deref()? {
            "Banned" => Some(0),
            "Limited" => Some(1),
            "Semi-Limited" => Some(2),
            _ => None,
        }
    }

    /// Traduz para o modelo do nucleo.
    pub fn to_card(&self) -> Card {
        Card {
            id: self.canonical_id(),
            name: self.name.clone(),
            supertype: self.supertype(),
            frame: self.frame(),
            desc: self.desc.clone(),
            archetype: self.archetype.clone(),
            attribute: self.attribute(),
            race: self.race.clone(),
            // Link monsters nao tem nivel; o rating cumpre o papel.
            level: self.level.or(self.linkval),
            atk: self.atk,
            def: self.def,
            limit: self.limit(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ApiCard {
        ApiCard {
            id: 1,
            name: "Teste".into(),
            card_type: "Effect Monster".into(),
            desc: "texto".into(),
            archetype: None,
            attribute: Some("DARK".into()),
            race: Some("Spellcaster".into()),
            level: Some(4),
            linkval: None,
            atk: Some(1500),
            def: Some(1000),
            banlist_info: None,
            card_images: vec![],
        }
    }

    #[test]
    fn traduz_monstro_de_efeito() {
        let c = base().to_card();
        assert_eq!(c.supertype, Supertype::Monster);
        assert_eq!(c.frame, Frame::Effect);
        assert_eq!(c.attribute, Some(Attribute::Dark));
        assert_eq!(c.level, Some(4));
    }

    #[test]
    fn magica_e_armadilha() {
        let mut a = base();
        a.card_type = "Spell Card".into();
        assert_eq!(a.to_card().supertype, Supertype::Spell);

        let mut b = base();
        b.card_type = "Trap Card".into();
        assert_eq!(b.to_card().supertype, Supertype::Trap);
    }

    #[test]
    fn fusao_pendulo_e_classificada_como_fusao() {
        // O caso que quebra a deducao ingenua por ordem alfabetica.
        let mut a = base();
        a.card_type = "Pendulum Effect Fusion Monster".into();
        let c = a.to_card();
        assert_eq!(c.frame, Frame::Fusion);
        assert!(c.belongs_to_extra_deck());
    }

    #[test]
    fn link_usa_linkval_como_nivel() {
        let mut a = base();
        a.card_type = "Link Monster".into();
        a.level = None;
        a.linkval = Some(3);
        a.def = None;
        let c = a.to_card();
        assert_eq!(c.frame, Frame::Link);
        assert_eq!(c.level, Some(3));
        assert_eq!(c.def, None);
    }

    #[test]
    fn banlist_vira_limite_de_copias() {
        for (texto, esperado) in [("Banned", 0u8), ("Limited", 1), ("Semi-Limited", 2)] {
            let mut a = base();
            a.banlist_info = Some(BanlistInfo {
                ban_tcg: Some(texto.into()),
            });
            assert_eq!(a.to_card().limit, Some(esperado), "para {texto}");
        }
    }

    #[test]
    fn sem_banlist_o_limite_e_tres() {
        assert_eq!(base().to_card().max_copies(), 3);
    }

    #[test]
    fn all_ids_inclui_as_artes_alternativas() {
        let mut a = base();
        a.card_images = vec![CardImage { id: 1 }, CardImage { id: 777 }];
        assert_eq!(a.all_ids(), vec![1, 777]);
    }

    #[test]
    fn desserializa_json_real_da_api() {
        let json = r#"{"data":[{"id":46986414,"name":"Dark Magician","type":"Normal Monster",
            "desc":"The ultimate wizard.","atk":2500,"def":2100,"level":7,
            "race":"Spellcaster","attribute":"DARK",
            "card_images":[{"id":46986414},{"id":36996508}]}]}"#;
        let r: ApiResponse = serde_json::from_str(json).unwrap();
        assert_eq!(r.data.len(), 1);
        let c = r.data[0].to_card();
        assert_eq!(c.name, "Dark Magician");
        assert_eq!(c.frame, Frame::Normal);
        assert_eq!(r.data[0].all_ids(), vec![36996508, 46986414]);
    }
}

#[cfg(test)]
mod tests_canonico {
    use super::*;

    fn com_imagens(id: u32, imagens: &[u32]) -> ApiCard {
        ApiCard {
            id,
            name: "Ghost Ogre & Snow Rabbit".into(),
            card_type: "Effect Monster".into(),
            desc: String::new(),
            archetype: None,
            attribute: Some("LIGHT".into()),
            race: Some("Psychic".into()),
            level: Some(3),
            linkval: None,
            atk: Some(0),
            def: Some(1800),
            banlist_info: None,
            card_images: imagens.iter().map(|&id| CardImage { id }).collect(),
        }
    }

    /// Caso real: no lote a API devolveu `id: 59438931` com as imagens fora de
    /// ordem. Usar `id` ou a primeira imagem daria o passcode da arte
    /// alternativa, e o mesmo deck importado por nome e por passcode sairia
    /// diferente.
    #[test]
    fn id_do_lote_nao_vence_o_menor_passcode() {
        let c = com_imagens(59_438_931, &[59_438_931, 59_438_930]);
        assert_eq!(c.canonical_id(), 59_438_930);
        assert_eq!(c.to_card().id, 59_438_930);
    }

    #[test]
    fn consulta_por_id_preserva_a_arte_pedida() {
        // A API filtra `card_images` para a arte consultada, entao pedir a
        // arte alternativa de proposito continua devolvendo ela.
        let c = com_imagens(59_438_931, &[59_438_931]);
        assert_eq!(c.canonical_id(), 59_438_931);
    }

    #[test]
    fn carta_sem_arte_alternativa_fica_como_esta() {
        let c = com_imagens(27_204_311, &[27_204_311]);
        assert_eq!(c.canonical_id(), 27_204_311);
    }
}
