//! # ygo-core
//!
//! O nucleo de analise de decks de Yu-Gi-Oh!: parsing de `.ydk`, estatistica de
//! compra, simulacao de maos iniciais e classificacao heuristica de cartas.
//!
//! O crate e deliberadamente **livre de I/O**. Nao faz rede, nao le arquivo e
//! nao imprime nada. Isso mantem tudo testavel sem mock e permite compilar o
//! mesmo codigo para nativo e para WASM, que e a aposta arquitetural do projeto:
//! a simulacao roda no browser do usuario, sem servidor.
//!
//! ## Exemplo
//!
//! ```
//! use ygo_core::{ydk, hypergeom};
//!
//! let deck = ydk::parse("#main\n14558127\n14558127\n14558127\n")?;
//! assert_eq!(deck.copies_in_main(14558127), 3);
//!
//! // Chance de abrir com pelo menos 1 copia de uma carta 3x num deck de 40.
//! let p = hypergeom::chance_of_opening(40, 3, 5)?;
//! assert!((p - 0.3375).abs() < 0.001);
//! # Ok::<(), ygo_core::CoreError>(())
//! ```

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

pub mod analysis;
pub mod card;
pub mod casos;
pub mod classify;
pub mod condition;
pub mod cooccurrence;
pub mod db;
pub mod deck;
pub mod diff;
pub mod dsl;
pub mod error;
pub mod graph;
pub mod hypergeom;
pub mod import;
pub mod optimizer;
pub mod overrides;
pub mod rng;
pub mod simulation;
pub mod vulnerability;
pub mod ydk;

pub use analysis::{DeckAnalysis, analyze};
pub use card::{Card, CardId, Frame, Supertype};
pub use classify::{Classification, Role};
pub use condition::{CmpOp, Condition, GroupSet};
pub use db::CardDb;
pub use deck::{Deck, Zone};
pub use error::{CoreError, Result};
pub use simulation::{SimulationConfig, SimulationResult, simulate, simulate_many};

// Reexports dos modulos novos. `dsl::parse` e `ydk::parse` ficam de fora de
// proposito: dois `parse` na raiz seriam ambiguos na leitura, e o caminho
// pelo modulo ja diz o que esta sendo interpretado.
pub use diff::{DeckDiff, Finding, Severity, ValidationReport};
pub use dsl::ParseError;
pub use optimizer::{Objective, ObjectiveTerm, OptimizationReport, Optimizer, OptimizerConfig};
pub use vulnerability::{VulnerabilityConfig, VulnerabilityReport, analyze_vulnerability};
