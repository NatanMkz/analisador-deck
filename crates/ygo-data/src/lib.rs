//! # ygo-data
//!
//! A camada de I/O: busca cartas na [YGOPRODeck API] e guarda em cache local.
//!
//! Existe separada de `ygo-core` de proposito. O nucleo nao faz rede nem le
//! arquivo, o que o mantem testavel sem mock e compilavel para WASM; toda a
//! sujeira do mundo externo — HTTP, disco, JSON de terceiros — mora aqui.
//!
//! [YGOPRODeck API]: https://ygoprodeck.com/api-guide/

#![forbid(unsafe_code)]

pub mod api;
pub mod client;

pub use client::{Client, DataError};
