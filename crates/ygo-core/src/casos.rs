//! Casos de regressao da heuristica, feitos das correcoes que voce ja fez.
//!
//! Toda vez que alguem escreve uma linha num arquivo de papeis, esta dizendo
//! "a heuristica errou aqui, e a resposta certa e esta". Isso e dado rotulado
//! a mao, que e caro, e ate agora era jogado fora depois de usado.
//!
//! # Por que o teste nao cobra acerto
//!
//! O obvio seria guardar `(carta, papel certo)` e exigir que `classify`
//! acerte. Isso nasce vermelho: todo caso aqui e, por definicao, um caso que
//! a heuristica errou. A suite ficaria quebrada desde o primeiro registro e
//! ninguem poderia acrescentar um caso sem antes consertar a heuristica —
//! entao ninguem acrescentaria nenhum, e os dados continuariam no lixo.
//!
//! Cada caso guarda duas respostas: a da pessoa (`expected`) e a que a
//! heuristica deu quando o caso foi gravado (`heuristic`). O teste cobra que
//! a segunda nao mude. Assim:
//!
//! - registrar um erro conhecido nao quebra a build, so documenta;
//! - estragar algo que funcionava quebra, que e o ponto;
//! - consertar a heuristica tambem quebra, de proposito: obriga a atualizar
//!   o arquivo e deixa a melhora registrada em vez de passar batida.
//!
//! A acuracia sai junto, para dar para medir progresso em vez de achismo.

use serde::{Deserialize, Serialize};

use crate::card::Card;
use crate::classify::{self, Role};

/// Versao do formato do arquivo de casos.
pub const CASOS_VERSION: u32 = 1;

/// Uma carta, o papel que uma pessoa afirmou e o que a heuristica dizia.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Caso {
    /// A carta inteira, e nao so o passcode: o teste roda offline e tem de
    /// ser deterministico. Se dependesse da rede, mudanca na base da
    /// YGOPRODeck viraria falha de regressao aqui, culpando o codigo errado.
    pub card: Card,
    /// O papel afirmado pela pessoa.
    pub expected: Role,
    /// O que `classify` respondia quando o caso foi gravado.
    pub heuristic: Role,
    /// Por que a pessoa discordou. Sobrevive a regeracao do arquivo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Casos {
    pub version: u32,
    pub casos: Vec<Caso>,
}

impl Casos {
    pub fn new() -> Self {
        Self {
            version: CASOS_VERSION,
            casos: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.casos.is_empty()
    }

    pub fn len(&self) -> usize {
        self.casos.len()
    }
}

impl Default for Casos {
    fn default() -> Self {
        Self::new()
    }
}

/// O que mudou num caso desde que ele foi gravado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mudanca {
    /// Errava, agora acerta. Boa noticia que ainda assim pede atualizacao.
    Corrigiu,
    /// Acertava, agora erra. E para isto que a suite existe.
    Quebrou,
    /// Errava e continua errando, mas com outro papel.
    TrocouDeErro,
}

impl Mudanca {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Corrigiu => "passou a acertar",
            Self::Quebrou => "deixou de acertar",
            Self::TrocouDeErro => "mudou de erro",
        }
    }
}

/// Um caso cuja resposta da heuristica nao e mais a registrada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Divergencia {
    pub card_id: u32,
    pub card_name: String,
    pub expected: Role,
    /// O que estava gravado no arquivo.
    pub gravado: Role,
    /// O que `classify` responde agora.
    pub agora: Role,
    pub mudanca: Mudanca,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Relatorio {
    pub total: usize,
    /// Casos em que a heuristica, hoje, concorda com a pessoa.
    pub acertos: usize,
    /// Casos registrados como erro e que seguem errados do mesmo jeito.
    pub erros_conhecidos: usize,
    pub divergencias: Vec<Divergencia>,
}

impl Relatorio {
    /// Fracao de casos em que a heuristica concorda com a pessoa, hoje.
    ///
    /// Tende a ser baixa de proposito: este conjunto e feito so de cartas em
    /// que ela errou alguma vez, entao nao e a acuracia dela no geral. Serve
    /// para comparar consigo mesma ao longo do tempo.
    pub fn acuracia(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        self.acertos as f64 / self.total as f64
    }

    pub fn estavel(&self) -> bool {
        self.divergencias.is_empty()
    }
}

/// Roda a heuristica em cada caso e compara com o que foi gravado.
pub fn avaliar(casos: &Casos) -> Relatorio {
    let mut r = Relatorio {
        total: casos.casos.len(),
        acertos: 0,
        erros_conhecidos: 0,
        divergencias: Vec::new(),
    };

    for c in &casos.casos {
        let agora = classify::classify(&c.card).role;

        if agora == c.expected {
            r.acertos += 1;
        } else if agora == c.heuristic {
            r.erros_conhecidos += 1;
        }

        if agora != c.heuristic {
            let mudanca = if agora == c.expected {
                Mudanca::Corrigiu
            } else if c.heuristic == c.expected {
                Mudanca::Quebrou
            } else {
                Mudanca::TrocouDeErro
            };
            r.divergencias.push(Divergencia {
                card_id: c.card.id,
                card_name: c.card.name.clone(),
                expected: c.expected,
                gravado: c.heuristic,
                agora,
                mudanca,
            });
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Frame, Supertype};

    /// Carta de texto controlado: o que importa e o papel que ela provoca.
    fn carta(id: u32, nome: &str, desc: &str) -> Card {
        Card {
            id,
            name: nome.into(),
            supertype: Supertype::Spell,
            frame: Frame::Spell,
            desc: desc.into(),
            archetype: None,
            attribute: None,
            race: None,
            level: None,
            atk: None,
            def: None,
            limit: None,
        }
    }

    /// Uma busca generica: a heuristica le isto como consistencia.
    fn busca() -> Card {
        carta(
            1,
            "Busca Qualquer",
            "Add 1 card from your Deck to your hand.",
        )
    }

    fn casos_com(expected: Role, heuristic: Role) -> Casos {
        Casos {
            version: CASOS_VERSION,
            casos: vec![Caso {
                card: busca(),
                expected,
                heuristic,
                note: None,
            }],
        }
    }

    /// O papel que a heuristica de fato da para a carta de teste, para os
    /// casos abaixo nao dependerem de um chute meu sobre a classificacao.
    fn papel_real() -> Role {
        classify::classify(&busca()).role
    }

    #[test]
    fn erro_conhecido_nao_quebra_a_suite() {
        let real = papel_real();
        // A pessoa discorda, e o arquivo registra essa discordancia.
        let outro = if real == Role::Starter {
            Role::Garnet
        } else {
            Role::Starter
        };
        let r = avaliar(&casos_com(outro, real));
        assert!(r.estavel(), "nao deveria divergir: {:?}", r.divergencias);
        assert_eq!(r.erros_conhecidos, 1);
        assert_eq!(r.acertos, 0);
    }

    #[test]
    fn acerto_registrado_conta_como_acerto() {
        let real = papel_real();
        let r = avaliar(&casos_com(real, real));
        assert!(r.estavel());
        assert_eq!(r.acertos, 1);
        assert!((r.acuracia() - 1.0).abs() < 1e-12);
    }

    /// O caso que justifica a suite inteira.
    #[test]
    fn deixar_de_acertar_e_denunciado_como_quebra() {
        let real = papel_real();
        // Gravado como acerto, mas a heuristica de hoje responde outra coisa.
        let mentira = if real == Role::Filler {
            Role::Starter
        } else {
            Role::Filler
        };
        let casos = Casos {
            version: CASOS_VERSION,
            casos: vec![Caso {
                card: busca(),
                expected: mentira,
                heuristic: mentira,
                note: None,
            }],
        };
        let r = avaliar(&casos);
        assert_eq!(r.divergencias.len(), 1);
        assert_eq!(r.divergencias[0].mudanca, Mudanca::Quebrou);
        assert_eq!(r.divergencias[0].agora, real);
    }

    /// Melhorar tambem diverge: a melhora tem de ser registrada, nao sumir.
    #[test]
    fn passar_a_acertar_tambem_pede_atualizacao() {
        let real = papel_real();
        let errado = if real == Role::Garnet {
            Role::Filler
        } else {
            Role::Garnet
        };
        let casos = Casos {
            version: CASOS_VERSION,
            casos: vec![Caso {
                card: busca(),
                expected: real,
                heuristic: errado,
                note: None,
            }],
        };
        let r = avaliar(&casos);
        assert_eq!(r.divergencias.len(), 1);
        assert_eq!(r.divergencias[0].mudanca, Mudanca::Corrigiu);
        assert_eq!(
            r.acertos, 1,
            "acertar e acertar, mesmo divergindo do gravado"
        );
    }

    #[test]
    fn trocar_de_erro_e_distinguido_das_outras_mudancas() {
        let real = papel_real();
        let a = if real == Role::Garnet {
            Role::Filler
        } else {
            Role::Garnet
        };
        let b = if real == Role::HandTrap {
            Role::Extender
        } else {
            Role::HandTrap
        };
        let casos = Casos {
            version: CASOS_VERSION,
            casos: vec![Caso {
                card: busca(),
                expected: a,
                heuristic: b,
                note: None,
            }],
        };
        let r = avaliar(&casos);
        assert_eq!(r.divergencias[0].mudanca, Mudanca::TrocouDeErro);
    }

    #[test]
    fn nota_sobrevive_a_ida_e_volta_pelo_json() {
        let mut c = casos_com(Role::Starter, Role::Filler);
        c.casos[0].note = Some("busca tres cartas, mas aqui inicia a linha".into());
        let txt = serde_json::to_string(&c).unwrap();
        let volta: Casos = serde_json::from_str(&txt).unwrap();
        assert_eq!(volta, c);
    }

    #[test]
    fn sem_casos_nao_divide_por_zero() {
        let r = avaliar(&Casos::new());
        assert_eq!(r.acuracia(), 0.0);
        assert!(r.estavel());
    }
}
