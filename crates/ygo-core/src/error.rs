//! Erros do nucleo.

use thiserror::Error;

/// Falhas possiveis ao interpretar ou analisar um deck.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("linha {line}: passcode invalido {raw:?}")]
    InvalidPasscode { line: usize, raw: String },

    #[error("linha {line}: secao desconhecida {raw:?}")]
    UnknownSection { line: usize, raw: String },

    #[error("linha {line}: carta fora de qualquer secao (falta #main, #extra ou !side)")]
    CardOutsideSection { line: usize },

    #[error("o main deck tem {found} cartas; o permitido e de {min} a {max}")]
    MainDeckSize {
        found: usize,
        min: usize,
        max: usize,
    },

    #[error("o {zone} tem {found} cartas; o maximo e {max}")]
    ZoneTooLarge {
        zone: &'static str,
        found: usize,
        max: usize,
    },

    #[error("{name} aparece {found}x; o limite e {max}x")]
    CopyLimit {
        name: String,
        found: usize,
        max: usize,
    },

    #[error("carta {0} nao encontrada na base")]
    UnknownCard(u32),

    #[error("grupo {0:?} nao foi definido")]
    UnknownGroup(String),

    #[error("nao da para comprar {draws} cartas de um deck com {population}")]
    DrawsExceedPopulation { draws: usize, population: usize },
}

/// Alias de conveniencia.
pub type Result<T> = std::result::Result<T, CoreError>;
