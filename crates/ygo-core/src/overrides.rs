//! Correcao manual da classificacao automatica.
//!
//! A heuristica de [`crate::classify`] le o texto da carta e chuta um papel.
//! Ela acerta bastante e erra de vez em quando, e quando erra nao havia o que
//! fazer: o numero errado contaminava a taxa de abertura, a vulnerabilidade e
//! o otimizador de uma vez so.
//!
//! Este modulo e a valvula de escape. O formato e de uma linha por carta,
//! para ser facil de escrever a mao e de ler num diff:
//!
//! ```text
//! # Toon Table of Contents busca, mas a heuristica le como consistencia
//! 89997728 = starter
//! Pot of Prosperity = consistency
//! ```
//!
//! A chave e o passcode ou o nome em ingles; o valor, um papel de
//! [`Role::ALL`]. Comparacao de nome passa por [`crate::db::normalize_name`],
//! entao acentuacao, aspas curvas e espaco duplo nao atrapalham.
//!
//! Uma entrada que nao casa com nenhuma carta do deck nao e erro — o mesmo
//! arquivo serve para varios decks — mas e reportada por
//! [`Overrides::unused`], porque "digitei o nome errado" e indistinguivel de
//! "esta carta nao esta neste deck" se ninguem avisar.

use crate::card::{Card, CardId};
use crate::classify::{Classification, Role};
use crate::db::normalize_name;
use crate::deck::Deck;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// O que pode dar errado ao ler o arquivo, sempre com a linha.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OverrideError {
    #[error("linha {line}: esperava `chave = papel`, encontrei {raw:?}")]
    MissingEquals { line: usize, raw: String },

    #[error("linha {line}: falta a chave antes do `=`")]
    EmptyKey { line: usize },

    #[error("linha {line}: papel {found:?} nao existe; use um de: {known}")]
    UnknownRole {
        line: usize,
        found: String,
        known: String,
    },

    #[error("linha {line}: {key:?} ja foi definido na linha {first}")]
    Duplicate {
        line: usize,
        key: String,
        first: usize,
    },
}

/// Papel atribuido a mao, com a linha de onde veio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub role: Role,
    /// Linha do arquivo, contada a partir de 1. Serve para o relatorio
    /// apontar de volta para o que a pessoa escreveu.
    pub line: usize,
    /// A chave exatamente como foi digitada.
    ///
    /// A busca usa a forma normalizada, mas devolver "bingo machine go" para
    /// quem escreveu "Bingo Machine Go" faz a pessoa procurar um erro que
    /// nao esta la.
    pub raw: String,
}

/// As correcoes, prontas para consulta.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overrides {
    by_id: BTreeMap<CardId, Entry>,
    /// Chaveado pelo nome ja normalizado.
    by_name: BTreeMap<String, Entry>,
}

impl Overrides {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty() && self.by_name.is_empty()
    }

    pub fn len(&self) -> usize {
        self.by_id.len() + self.by_name.len()
    }

    /// As correcoes por passcode: `(passcode, papel)`.
    pub fn por_id(&self) -> impl Iterator<Item = (CardId, Role)> + '_ {
        self.by_id.iter().map(|(&id, e)| (id, e.role))
    }

    /// As correcoes por nome, na grafia original: `(nome, papel)`.
    ///
    /// Grafia original e nao a normalizada porque quem consome isto vai
    /// consultar a base por nome, e a base conhece "Bingo Machine, Go!!!",
    /// nao "bingo machine go".
    pub fn por_nome(&self) -> impl Iterator<Item = (&str, Role)> + '_ {
        self.by_name.values().map(|e| (e.raw.as_str(), e.role))
    }

    /// O papel definido para esta carta, se houver.
    ///
    /// O passcode ganha do nome: e a chave que nao tem ambiguidade, entao
    /// quem escreveu um passcode foi mais especifico de proposito.
    pub fn role_for(&self, card: &Card) -> Option<Role> {
        if let Some(e) = self.by_id.get(&card.id) {
            return Some(e.role);
        }
        self.by_name
            .get(&normalize_name(&card.name))
            .map(|e| e.role)
    }

    /// As chaves que nao casaram com nenhuma carta do deck.
    ///
    /// Devolve o texto como a pessoa escreveu, para a mensagem ser
    /// reconhecivel, junto da linha.
    pub fn unused(&self, deck: &Deck, db: &crate::db::CardDb) -> Vec<(String, usize)> {
        let mut ids = std::collections::BTreeSet::new();
        let mut nomes = std::collections::BTreeSet::new();
        for zona in [&deck.main, &deck.extra, &deck.side] {
            for &id in zona {
                ids.insert(id);
                if let Some(c) = db.get(id) {
                    nomes.insert(normalize_name(&c.name));
                }
            }
        }

        let mut out: Vec<(String, usize)> = Vec::new();
        for (id, e) in &self.by_id {
            if !ids.contains(id) {
                out.push((e.raw.clone(), e.line));
            }
        }
        for (nome, e) in &self.by_name {
            if !nomes.contains(nome) {
                out.push((e.raw.clone(), e.line));
            }
        }
        out.sort_by_key(|(_, linha)| *linha);
        out
    }
}

/// Classificacao devolvida quando o papel veio do arquivo.
///
/// Confianca 1.0 nao e bravata da heuristica: e uma pessoa afirmando o papel.
pub fn manual(role: Role) -> Classification {
    Classification::manual(role)
}

fn papeis_conhecidos() -> String {
    Role::ALL
        .iter()
        .map(|r| r.label())
        .collect::<Vec<_>>()
        .join(", ")
}

fn papel_por_rotulo(s: &str) -> Option<Role> {
    let alvo = s.trim().to_lowercase();
    Role::ALL.iter().copied().find(|r| r.label() == alvo)
}

/// Le o arquivo de correcoes.
///
/// Linhas vazias e as que comecam por `#` sao ignoradas; `#` tambem corta o
/// resto de uma linha, para caber o motivo ao lado da correcao.
pub fn parse(input: &str) -> Result<Overrides, OverrideError> {
    let mut out = Overrides::new();
    // So para apontar a primeira ocorrencia numa duplicata.
    let mut vistos: BTreeMap<String, usize> = BTreeMap::new();

    for (i, bruta) in input.lines().enumerate() {
        let line = i + 1;
        let sem_comentario = bruta.split('#').next().unwrap_or("");
        let texto = sem_comentario.trim();
        if texto.is_empty() {
            continue;
        }

        let Some((chave, valor)) = texto.split_once('=') else {
            return Err(OverrideError::MissingEquals {
                line,
                raw: texto.to_string(),
            });
        };

        let chave = chave.trim();
        if chave.is_empty() {
            return Err(OverrideError::EmptyKey { line });
        }

        let Some(role) = papel_por_rotulo(valor) else {
            return Err(OverrideError::UnknownRole {
                line,
                found: valor.trim().to_string(),
                known: papeis_conhecidos(),
            });
        };

        // Uma chave so pode ser definida uma vez. Duas linhas discordando
        // seriam resolvidas pela ordem, que e exatamente o tipo de regra que
        // ninguem lembra na hora de editar o arquivo.
        let canonica = match chave.parse::<CardId>() {
            Ok(id) => format!("#{id}"),
            Err(_) => normalize_name(chave),
        };
        if let Some(&first) = vistos.get(&canonica) {
            return Err(OverrideError::Duplicate {
                line,
                key: chave.to_string(),
                first,
            });
        }
        vistos.insert(canonica, line);

        match chave.parse::<CardId>() {
            Ok(id) => {
                out.by_id.insert(
                    id,
                    Entry {
                        role,
                        line,
                        raw: chave.to_string(),
                    },
                );
            }
            Err(_) => {
                out.by_name.insert(
                    normalize_name(chave),
                    Entry {
                        role,
                        line,
                        raw: chave.to_string(),
                    },
                );
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Frame, Supertype};

    fn carta(id: CardId, nome: &str) -> Card {
        Card {
            id,
            name: nome.to_string(),
            supertype: Supertype::Spell,
            frame: Frame::Spell,
            desc: String::new(),
            archetype: None,
            attribute: None,
            race: None,
            level: None,
            atk: None,
            def: None,
            limit: None,
        }
    }

    #[test]
    fn le_passcode_e_nome() {
        let o = parse("8240199 = starter\nPot of Prosperity = consistency\n").unwrap();
        assert_eq!(o.len(), 2);
        assert_eq!(
            o.role_for(&carta(8240199, "Sage with Eyes of Blue")),
            Some(Role::Starter)
        );
        assert_eq!(
            o.role_for(&carta(84211599, "Pot of Prosperity")),
            Some(Role::Consistency)
        );
    }

    #[test]
    fn ignora_vazias_e_comentarios() {
        let o = parse("\n# tudo isto some\n\n  # inclusive indentado\n8240199 = garnet\n").unwrap();
        assert_eq!(o.len(), 1);
    }

    #[test]
    fn comentario_no_fim_da_linha_nao_entra_no_papel() {
        let o = parse("8240199 = starter # busca, a heuristica nao viu\n").unwrap();
        assert_eq!(
            o.role_for(&carta(8240199, "qualquer")),
            Some(Role::Starter),
            "o texto depois do # nao deveria virar parte do papel"
        );
    }

    #[test]
    fn nome_compara_normalizado() {
        // Aspas curvas e espaco duplo sao o que se ganha ao copiar de um site.
        let o = parse("Maiden  with  Eyes of Blue = starter\n").unwrap();
        assert_eq!(
            o.role_for(&carta(1, "Maiden with Eyes of Blue")),
            Some(Role::Starter)
        );
    }

    #[test]
    fn passcode_ganha_do_nome() {
        let o = parse("Pot of Prosperity = garnet\n84211599 = consistency\n").unwrap();
        assert_eq!(
            o.role_for(&carta(84211599, "Pot of Prosperity")),
            Some(Role::Consistency),
            "a chave mais especifica deveria vencer"
        );
    }

    #[test]
    fn papel_desconhecido_aponta_a_linha_e_os_validos() {
        let e = parse("# nota\n8240199 = superstar\n").unwrap_err();
        match e {
            OverrideError::UnknownRole { line, found, known } => {
                assert_eq!(line, 2);
                assert_eq!(found, "superstar");
                assert!(known.contains("starter"), "deveria listar os validos");
            }
            outro => panic!("erro inesperado: {outro:?}"),
        }
    }

    #[test]
    fn linha_sem_igual_e_erro_com_a_linha() {
        let e = parse("8240199 starter\n").unwrap_err();
        assert!(matches!(e, OverrideError::MissingEquals { line: 1, .. }));
    }

    #[test]
    fn chave_vazia_e_erro() {
        assert!(matches!(
            parse("= starter\n").unwrap_err(),
            OverrideError::EmptyKey { line: 1 }
        ));
    }

    #[test]
    fn chave_repetida_aponta_as_duas_linhas() {
        let e = parse("8240199 = starter\n8240199 = garnet\n").unwrap_err();
        match e {
            OverrideError::Duplicate { line, first, .. } => {
                assert_eq!((line, first), (2, 1));
            }
            outro => panic!("erro inesperado: {outro:?}"),
        }
    }

    #[test]
    fn repeticao_por_nome_tambem_e_pega_apesar_da_grafia() {
        assert!(matches!(
            parse("Pot of Prosperity = garnet\npot  of  prosperity = starter\n").unwrap_err(),
            OverrideError::Duplicate {
                line: 2,
                first: 1,
                ..
            }
        ));
    }

    #[test]
    fn entrada_que_nao_casa_com_o_deck_e_reportada() {
        let db: crate::db::CardDb = [carta(10, "Esta Esta No Deck")].into_iter().collect();
        let deck = Deck {
            main: vec![10],
            extra: vec![],
            side: vec![],
        };

        let o = parse("10 = starter\n999 = garnet\nNome Que Nao Existe = filler\n").unwrap();
        let sobrando = o.unused(&deck, &db);

        // Devolve a grafia original, nao a normalizada: e o que a pessoa
        // procura no arquivo dela.
        let chaves: Vec<&str> = sobrando.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(chaves, vec!["999", "Nome Que Nao Existe"]);
        assert_eq!(sobrando[0].1, 2, "deveria apontar a linha de origem");
    }

    #[test]
    fn override_vence_a_heuristica_nos_grupos() {
        // Pot of Prosperity cai em "consistency" pela heuristica; aqui a
        // pessoa afirma que para este deck ela conta como starter.
        let db: crate::db::CardDb = [carta(84211599, "Pot of Prosperity")].into_iter().collect();
        let deck = Deck {
            main: vec![84211599; 3],
            extra: vec![],
            side: vec![],
        };

        let (_, sem) = crate::analysis::groups_from_roles(&deck, &db);
        let o = parse("Pot of Prosperity = starter\n").unwrap();
        let (grupos, com) = crate::analysis::groups_from_roles_with(&deck, &db, &o);

        assert_ne!(sem[&84211599].role, Role::Starter, "premissa do teste");
        assert_eq!(com[&84211599].role, Role::Starter);
        assert_eq!(com[&84211599].confidence, 1.0);
        // `members` e um conjunto: tres copias do mesmo passcode sao um membro.
        assert!(
            grupos
                .members("starter")
                .is_some_and(|m| m.contains(&84211599))
        );
        assert!(
            grupos.members("consistency").is_some_and(|m| m.is_empty()),
            "o papel heuristico nao deveria ter sobrado"
        );
    }

    #[test]
    fn arquivo_vazio_nao_muda_nada() {
        let o = parse("# so comentario\n\n").unwrap();
        assert!(o.is_empty());
        assert_eq!(o.role_for(&carta(1, "x")), None);
    }
}
